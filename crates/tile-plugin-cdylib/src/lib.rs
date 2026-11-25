//! The tile as a shared object: `kant-tile/1` behind the C ABI the pastebin
//! already loads.
//!
//! ```
//! tile_ping()            -> 1 when alive
//! tile_render(input)     -> char* JSON, caller frees with tile_free_result
//! tile_free_result(ptr)  -> void
//! tile_version()         -> char* static-ish version string
//! ```
//!
//! The functions are deliberately the same three names `src/tiles.rs` and
//! `src/tile_mount.rs` in the pastebin look up, so this file drops into either
//! loader with no change on the host side.

use std::ffi::{c_char, CStr, CString};

/// A tile that answers 1 is loadable. The pastebin refuses one that answers
/// anything else, and refuses a library missing `tile_free_result` because the
/// returned buffer would leak on every render.
#[no_mangle]
pub extern "C" fn tile_ping() -> i32 {
    1
}

#[no_mangle]
pub extern "C" fn tile_version() -> *mut c_char {
    owned(tile_core::VERSION)
}

/// One request string in, one JSON answer out.
#[no_mangle]
pub extern "C" fn tile_render(input: *const c_char) -> *mut c_char {
    if input.is_null() {
        return owned(r#"{"error":"tile_render: null input"}"#);
    }
    // SAFETY: the loader contract is a NUL-terminated C string; `from_ptr` is
    // the only read and the borrow ends with the statement.
    let text = unsafe { CStr::from_ptr(input) }
        .to_string_lossy()
        .into_owned();
    owned(tile_core::respond(&text))
}

/// Free a string `tile_render` or `tile_version` returned. A null pointer is a
/// no-op, because the ABI may not assume the caller checked first.
#[no_mangle]
pub unsafe extern "C" fn tile_free_result(pointer: *mut c_char) {
    if !pointer.is_null() {
        drop(CString::from_raw(pointer));
    }
}

fn owned(text: impl AsRef<str>) -> *mut c_char {
    let bytes = text.as_ref().as_bytes();
    // The answer is JSON produced by our own encoder, which escapes control
    // characters, so an interior NUL cannot occur; the fallback keeps a panic
    // out of a `cdylib` boundary regardless.
    match CString::new(bytes) {
        Ok(s) => s.into_raw(),
        Err(_) => CString::new(r#"{"error":"result contained a NUL byte"}"#)
            .expect("literal has no NUL")
            .into_raw(),
    }
}
