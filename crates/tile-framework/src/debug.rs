//! Debug logging for tiles, pages, and server operations.

/// Debug logging, enabled by the `TILE_DEBUG` environment variable.
#[macro_export]
macro_rules! debug_log {
    ($($arg:tt)*) => {{
        if std::env::var("TILE_DEBUG").is_ok() {
            eprintln!("[TILE-DEBUG] {}", format_args!($($arg)*));
        }
    }};
}

/// Enable debug logging globally (equivalent to setting `TILE_DEBUG=1`).
pub fn init_debug_logging() {
    std::env::set_var("TILE_DEBUG", "1");
}

/// Set whether debug logging is enabled (for tests).
pub fn debug_enabled() -> bool {
    std::env::var("TILE_DEBUG").is_ok()
}

pub use debug_log;