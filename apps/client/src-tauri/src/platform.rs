//! Compile-time host platform constants for `shiro-reader-client`.

pub const CAN_PICK_LIBRARY_DIR: bool = !cfg!(target_os = "android");
pub const CAN_CONFIGURE_LOG_LEVEL: bool = !cfg!(target_os = "android");
pub const CAN_IMPORT_BOOKS: bool = true;
pub const RETAIN_COMPLETED_IMPORTS: bool = cfg!(target_os = "android");
pub const CAN_ENUMERATE_SYSTEM_FONTS: bool = !cfg!(target_os = "android");

pub const COVER_URL_BASE: &str = if cfg!(any(target_os = "android", target_os = "windows")) {
    "http://shiro-cover.localhost/book/"
} else {
    "shiro-cover://localhost/book/"
};

pub const FONT_URL_BASE: &str = if cfg!(any(target_os = "android", target_os = "windows")) {
    "http://shiro-font.localhost/font/"
} else {
    "shiro-font://localhost/font/"
};

pub const DEFAULT_DEVICE_MODEL_LABEL: &str = if cfg!(target_os = "windows") {
    "ShiroReader Windows"
} else if cfg!(target_os = "macos") {
    "ShiroReader macOS"
} else if cfg!(target_os = "android") {
    "ShiroReader Android"
} else {
    "ShiroReader Linux"
};

