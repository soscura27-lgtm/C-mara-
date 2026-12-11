//! Lente: cámara nativa para Android escrita en Rust.
//!
//! Los módulos de procesamiento (`imaging`, `exif`, `settings`, `version`) no dependen de Android
//! y se prueban en la PC con `cargo test`. El resto solo existe al compilar para Android.

pub mod color;
pub mod dng;
pub mod exif;
pub mod imaging;
pub mod settings;
pub mod stab;
pub mod tutorial;
pub mod version;
pub mod vstab;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod app;
#[cfg(target_os = "android")]
mod bus;
#[cfg(target_os = "android")]
mod camera;
#[cfg(target_os = "android")]
mod gfx;
#[cfg(target_os = "android")]
mod input;
#[cfg(target_os = "android")]
mod logbuf;
#[cfg(target_os = "android")]
mod recorder;
#[cfg(target_os = "android")]
mod sensors;
#[cfg(target_os = "android")]
mod stacker;
#[cfg(target_os = "android")]
mod storage;
#[cfg(target_os = "android")]
mod ui;
#[cfg(target_os = "android")]
mod update;

/// Punto de entrada que llama NativeActivity (vía android-activity).
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    app::run(app);
}
