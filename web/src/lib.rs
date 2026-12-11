//! Browser frontend for sneswasm, written in Rust (wasm-bindgen + web-sys).
//!
//! - `logic`: platform-independent helpers (file detection, key map, base64,
//!   save validation), unit-tested natively
//! - `dom`: small browser helpers
//! - `idb`: IndexedDB key/value store (save states, cartridge `.srm`s, last game)
//! - `app`: emulator state, audio/video output, persistence and actions
//! - `ui`: wires `static/index.html` to `App`

pub mod logic;

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod dom;
#[cfg(target_arch = "wasm32")]
mod idb;
#[cfg(target_arch = "wasm32")]
mod ui;
