//! The tile reached by FFI: a native process that `dlopen`s the `.so` and calls
//! the three symbols.
//!
//! This exists because the pastebin's two loaders are the only consumers the
//! plugin has had, and a plugin you cannot call from anything but its first
//! host is not really an ABI. `tile-ffi` is the proof that the `.so` is a
//! plugin: it takes a path and a body, calls `tile_ping`, then `tile_render`,
//! and reclaims the answer with `tile_free_result` — the whole contract, with
//! no Rust types crossing the boundary.
//!
//! ```bash
//! tile-ffi target/release/libtile_plugin.so diagram.puml
//! echo '@startuml
//! A -> B
//! @enduml' | tile-ffi target/release/libtile_plugin.so -
//! ```

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::Read;
use std::path::Path;

const RTLD_NOW: c_int = 2;

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlerror() -> *mut c_char;
}

type Ping = unsafe extern "C" fn() -> c_int;
type Render = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type Free = unsafe extern "C" fn(*mut c_char);

fn last_dl_error() -> String {
    // SAFETY: `dlerror` returns a NUL-terminated string owned by the loader, or
    // a null pointer when there is no error to report.
    unsafe {
        let message = dlerror();
        if message.is_null() {
            "unknown dynamic loader error".to_string()
        } else {
            CStr::from_ptr(message).to_string_lossy().into_owned()
        }
    }
}

struct Library(*mut c_void);

impl Library {
    fn open(path: &Path) -> Result<Library, String> {
        let c_path = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| format!("path contains a NUL byte: {}", path.display()))?;
        // SAFETY: `c_path` outlives the call and `RTLD_NOW` resolves every
        // symbol up front, so a missing one fails here rather than at call time.
        let handle = unsafe { dlopen(c_path.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return Err(format!("dlopen {}: {}", path.display(), last_dl_error()));
        }
        Ok(Library(handle))
    }

    fn symbol<T: Copy>(&self, name: &str) -> Result<T, String> {
        let c_name = CString::new(name).expect("symbol names are literals");
        // SAFETY: `dlsym` returns a pointer to the symbol, or null with an
        // error in `dlerror`; the caller's `T` is the signature checked by the
        // ABI test below.
        let pointer = unsafe { dlsym(self.0, c_name.as_ptr()) };
        if pointer.is_null() {
            return Err(format!("symbol {name}: {}", last_dl_error()));
        }
        // SAFETY: `dlsym`'s contract is that the address is valid for the type
        // it names. `T` is a bare `extern "C" fn` pointer, same size as a
        // data pointer on every target this builds for.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&pointer) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the handle came from `dlopen` and is closed exactly once.
        unsafe {
            dlclose(self.0);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: tile-ffi <tile.so> <file|->\n       reads the body from the file, or stdin for `-`");
        std::process::exit(2);
    }
    if let Err(error) = run(&args[0], &args[1]) {
        eprintln!("tile-ffi: {error}");
        std::process::exit(1);
    }
}

fn run(library_path: &str, body_source: &str) -> Result<(), String> {
    let body = if body_source == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("stdin: {e}"))?;
        text
    } else {
        std::fs::read_to_string(body_source).map_err(|e| format!("{body_source}: {e}"))?
    };

    let library = Library::open(Path::new(library_path))?;
    let ping: Ping = library.symbol("tile_ping")?;
    let render: Render = library.symbol("tile_render")?;
    let free: Free = library.symbol("tile_free_result")?;

    // SAFETY: the loaded symbol is the tile's `tile_ping`, which takes no
    // arguments and returns the liveness integer.
    let alive = unsafe { ping() };
    if alive != 1 {
        return Err(format!("tile_ping returned {alive}, expected 1"));
    }

    let c_body = CString::new(body.replace('\0', "\u{fffd}"))
        .map_err(|e| format!("body is not a C string: {e}"))?;
    // SAFETY: the symbol is `tile_render`, the argument is a live NUL-terminated
    // string, and the answer is freed exactly once below.
    let answer = unsafe { render(c_body.as_ptr()) };
    if answer.is_null() {
        return Err("tile_render returned a null pointer".to_string());
    }
    // SAFETY: the answer is the loader-owned C string `tile_render` returned.
    let text = unsafe { CStr::from_ptr(answer) }.to_string_lossy().into_owned();
    // SAFETY: `free` is `tile_free_result` and `answer` has not been freed yet.
    unsafe {
        free(answer);
    }

    println!("{text}");
    Ok(())
}
