//! The tile as a wasm module — no wasm-bindgen, no imports, one ABI to learn.
//!
//! Any host takes `WebAssembly.instantiateStreaming` on the module that
//! `tile-server` serves at `/app/tile_plugin_wasm.wasm`; nothing needs glue
//! generated for it if the module exports exactly this. (The app in
//! `tile-webapp` is a Rust crate that links `tile-core` through wasm-bindgen
//! instead — this module is the form for hosts with no bindings at all.):
//!
//! ```text
//! memory                      exported linear memory
//! tile_ping() -> i32          1 when alive
//! tile_alloc(len: i32) -> i32 a buffer the caller writes its request into
//! tile_render(ptr, len) -> i32  0 ok, non-zero refused
//! tile_result_ptr() -> i32    the answer's first byte
//! tile_result_len() -> i32    the answer's length
//! tile_free_result(ptr)       release the answer
//! tile_free(ptr, len)         release a buffer from tile_alloc
//! ```
//!
//! Strings travel as (pointer, length) because there is no C string in wasm and
//! no allocator on the other side of the boundary. The buffer is leaked out of
//! a `Vec` and reclaimed on `tile_free`, so the caller owns exactly one
//! allocation per call — the same discipline as the `.so`'s `CString`.

use std::os::raw::c_int;

use tile_core as core;

/// The last answer's address and length. Both are written and read by value
/// only — no reference to a `static mut` exists at any point, and wasm is
/// single-threaded.
static mut RESULT_PTR: *const u8 = std::ptr::null();
static mut RESULT_LEN: usize = 0;

#[no_mangle]
pub extern "C" fn tile_ping() -> c_int {
    1
}

/// Reserve `len` bytes for the caller's request. Returns 0 when the length is
/// not a sane allocation, which the caller must treat as a refusal.
#[no_mangle]
pub extern "C" fn tile_alloc(len: usize) -> *mut u8 {
    if len == 0 || len > 16 * 1024 * 1024 {
        return std::ptr::null_mut();
    }
    let mut buffer = Vec::<u8>::with_capacity(len);
    let pointer = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    pointer
}

/// Render the request that lives at `(pointer, len)`.
#[no_mangle]
pub extern "C" fn tile_render(pointer: *const u8, len: usize) -> c_int {
    if pointer.is_null() || len == 0 || len > 16 * 1024 * 1024 {
        return 1;
    }
    // SAFETY: the caller allocated this buffer with `tile_alloc(len)` and wrote
    // `len` bytes into it; the slice does not outlive the call.
    let bytes = unsafe { std::slice::from_raw_parts(pointer, len) };
    let request = String::from_utf8_lossy(bytes);
    publish(core::respond(&request))
}

/// The tile manifest, so a Worker or a page does not have to keep its own copy
/// of the names. Read it through `tile_result_ptr`/`tile_result_len`, then
/// `tile_free_result` it like any other answer.
#[no_mangle]
pub extern "C" fn tile_manifest() -> c_int {
    publish(core::tiles::manifest().dump())
}

fn publish(answer: String) -> c_int {
    let mut leaked = answer.into_bytes().into_boxed_slice();
    let result = leaked.as_mut_ptr();
    unsafe {
        RESULT_PTR = result;
        RESULT_LEN = leaked.len();
    }
    std::mem::forget(leaked);
    if result.is_null() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn tile_result_ptr() -> *const u8 {
    // The pointer `tile_render` leaked. The host reads the answer through this
    // and `tile_result_len`, then hands the pointer to `tile_free_result`.
    unsafe { RESULT_PTR }
}

#[no_mangle]
pub extern "C" fn tile_result_len() -> usize {
    unsafe { RESULT_LEN }
}

/// Release the answer from the last `tile_render`.
#[no_mangle]
pub extern "C" fn tile_free_result(pointer: *mut u8) {
    let len = unsafe { RESULT_LEN };
    if pointer.is_null() || len == 0 {
        return;
    }
    // SAFETY: rebuild exactly the box `tile_render` leaked.
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(pointer, len)));
        RESULT_PTR = std::ptr::null();
        RESULT_LEN = 0;
    }
}

/// Release a request buffer from `tile_alloc`.
#[no_mangle]
pub extern "C" fn tile_free(pointer: *mut u8, len: usize) {
    if pointer.is_null() || len == 0 {
        return;
    }
    // SAFETY: the buffer was allocated with this capacity and never shrunk.
    unsafe {
        drop(Vec::from_raw_parts(pointer, 0, len));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ABI's result buffer is a `static mut` (single-threaded in wasm);
    /// on the host test target these tests run in parallel threads, so they
    /// must not publish/read/free it concurrently.
    static ABI_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The ABI exercised in the order a host calls it: allocate, write,
    /// render, read the answer, free both. This runs on the host target, which
    /// is the same code the wasm module exports — the wasm build proves the
    /// target links; this proves the calls are right.
    #[test]
    fn renders_through_the_abi() {
        let _guard = ABI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(tile_ping(), 1);
        let request = b"@startuml\nA -> B\n@enduml";
        let buffer = tile_alloc(request.len());
        assert!(!buffer.is_null());
        // SAFETY: the buffer is `request.len()` bytes and the copy fits.
        unsafe { std::ptr::copy_nonoverlapping(request.as_ptr(), buffer, request.len()) };
        assert_eq!(tile_render(buffer, request.len()), 0);

        let pointer = tile_result_ptr();
        let length = tile_result_len();
        assert!(length > 0);
        // SAFETY: `tile_result_ptr`/`tile_result_len` describe the answer.
        let answer = unsafe { std::slice::from_raw_parts(pointer, length) };
        let answer = String::from_utf8_lossy(answer).into_owned();
        assert!(answer.contains("\"tile\":\"plantuml\""), "{answer}");
        assert!(answer.contains("PlantUML") || answer.contains("plantuml"));

        tile_free_result(pointer as *mut u8);
        tile_free(buffer, request.len());
        assert_eq!(tile_result_len(), 0);
    }

    #[test]
    fn publishes_the_manifest() {
        let _guard = ABI_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(tile_manifest(), 0);
        let pointer = tile_result_ptr();
        let length = tile_result_len();
        // SAFETY: the answer is the buffer `publish` leaked.
        let answer = unsafe { std::slice::from_raw_parts(pointer, length) };
        let answer = String::from_utf8_lossy(answer).into_owned();
        assert!(answer.contains("\"count\":10"), "{answer}");
        tile_free_result(pointer as *mut u8);
    }

    #[test]
    fn refuses_a_null_request() {
        assert_eq!(tile_render(std::ptr::null(), 4), 1);
        assert_eq!(tile_render(std::ptr::null_mut(), 0), 1);
    }
}
