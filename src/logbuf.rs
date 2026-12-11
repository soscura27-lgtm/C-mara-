//! Registro propio: escribe en logcat y además guarda las últimas líneas en memoria para
//! mostrarlas en Ajustes ▸ Diagnóstico (así se pueden ver los errores sin computadora).

use std::collections::VecDeque;
use std::ffi::CString;
use std::sync::Mutex;
use std::time::Instant;

static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
const CAP: usize = 400;

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let msg = format!("{}", r.args());
        let prio = match r.level() {
            log::Level::Error => 6,
            log::Level::Warn => 5,
            _ => 4,
        };
        if let (Ok(tag), Ok(text)) = (CString::new("Lente"), CString::new(msg.replace('\0', " "))) {
            unsafe { ndk_sys::__android_log_write(prio, tag.as_ptr(), text.as_ptr()) };
        }
        let t = START.get_or_init(Instant::now).elapsed().as_secs_f32();
        let level = match r.level() {
            log::Level::Error => "ERROR",
            log::Level::Warn => "AVISO",
            _ => "info",
        };
        if let Ok(mut l) = LINES.lock() {
            l.push_back(format!("{t:7.2}s {level} {msg}"));
            while l.len() > CAP {
                l.pop_front();
            }
        }
    }

    fn flush(&self) {}
}

static LOGGER: Logger = Logger;

pub fn init() {
    START.get_or_init(Instant::now);
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// Últimas líneas del registro (la más nueva al final).
pub fn lines() -> Vec<String> {
    LINES.lock().map(|l| l.iter().cloned().collect()).unwrap_or_default()
}

pub fn clear() {
    if let Ok(mut l) = LINES.lock() {
        l.clear();
    }
}
