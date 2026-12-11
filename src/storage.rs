//! Guardado en la galería (DCIM/Lente) en un hilo aparte para no trabar la cámara.

use crate::android;
use crate::bus::{AppEvent, Bus};
use crate::camera::{JpegSink, RawSink};
use crate::dng::{self, DngInfo};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};

/// Fecha y hora local.
#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
    pub millis: u32,
    pub epoch_ms: i64,
}

impl Stamp {
    pub fn now() -> Stamp {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let secs = now.as_secs() as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&secs, &mut tm) };
        Stamp {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            min: tm.tm_min as u32,
            sec: tm.tm_sec as u32,
            millis: now.subsec_millis(),
            epoch_ms: now.as_millis() as i64,
        }
    }

    /// "20261210_213015"
    pub fn file_part(&self) -> String {
        format!(
            "{:04}{:02}{:02}_{:02}{:02}{:02}",
            self.year, self.month, self.day, self.hour, self.min, self.sec
        )
    }

    /// "2026:12:10 21:30:15" (formato EXIF)
    pub fn exif(&self) -> String {
        format!(
            "{:04}:{:02}:{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.min, self.sec
        )
    }
}

pub struct ShotMeta {
    pub name: String,
    pub date_ms: i64,
}

enum Job {
    Photo { name: String, bytes: Vec<u8>, date_ms: i64 },
    Dng { name: String, w: u32, h: u32, data: Vec<u16>, info: Box<DngInfo>, date_ms: i64 },
}

fn save(bus: &Bus, name: String, mime: &'static str, bytes: &[u8], date_ms: i64) {
    match android::media_save_bytes(&name, mime, bytes, date_ms) {
        Ok(uri) => {
            log::info!("Guardado {name} ({} KB)", bytes.len() / 1024);
            bus.send(AppEvent::Saved { uri, mime, video: false, name })
        }
        Err(e) => {
            log::error!("No se guardó {name}: {e}");
            bus.send(AppEvent::Error(format!("No se guardó {name}: {e}")))
        }
    }
}

#[derive(Clone)]
pub struct Saver {
    tx: Sender<Job>,
}

impl Saver {
    pub fn spawn(bus: Bus) -> Saver {
        let (tx, rx) = channel::<Job>();
        let _ = std::thread::Builder::new().name("guardado".into()).spawn(move || {
            android::attach_thread();
            while let Ok(job) = rx.recv() {
                match job {
                    Job::Photo { name, bytes, date_ms } => {
                        save(&bus, name, "image/jpeg", &bytes, date_ms);
                    }
                    Job::Dng { name, w, h, data, info, date_ms } => {
                        let bytes = dng::write_dng(&data, w, h, &info);
                        drop(data);
                        save(&bus, name, "image/x-adobe-dng", &bytes, date_ms);
                    }
                }
            }
        });
        Saver { tx }
    }

    pub fn save_photo(&self, name: String, bytes: Vec<u8>, date_ms: i64) {
        let _ = self.tx.send(Job::Photo { name, bytes, date_ms });
    }

    fn save_dng(&self, name: String, w: u32, h: u32, data: Vec<u16>, info: DngInfo, date_ms: i64) {
        let _ = self.tx.send(Job::Dng { name, w, h, data, info: Box::new(info), date_ms });
    }
}

/// Recibe las fotos JPEG que llegan de la cámara y las manda a guardar con su nombre.
pub struct JpegReceiver {
    saver: Saver,
    bus: Bus,
    pending: Mutex<VecDeque<ShotMeta>>,
}

impl JpegReceiver {
    pub fn new(saver: Saver, bus: Bus) -> JpegReceiver {
        JpegReceiver { saver, bus, pending: Mutex::new(VecDeque::new()) }
    }

    /// Avisa que vienen fotos con estos nombres (horquillado: _EV-2, _EV0...).
    pub fn expect_named(&self, names: Vec<String>) {
        let st = Stamp::now();
        if let Ok(mut p) = self.pending.lock() {
            p.clear();
            for (i, name) in names.into_iter().enumerate() {
                p.push_back(ShotMeta { name, date_ms: st.epoch_ms + i as i64 });
            }
        }
    }

    /// Agrega una foto más a la cola sin borrar las que ya venían (ráfaga mantenida).
    pub fn push_named(&self, name: String) {
        let st = Stamp::now();
        if let Ok(mut p) = self.pending.lock() {
            p.push_back(ShotMeta { name, date_ms: st.epoch_ms });
        }
    }

    /// Avisa que vienen `count` fotos (una sola o una ráfaga).
    pub fn expect(&self, count: usize) {
        let st = Stamp::now();
        let base = format!("IMG_{}", st.file_part());
        if let Ok(mut p) = self.pending.lock() {
            p.clear();
            for i in 0..count {
                let name = if count == 1 {
                    format!("{base}_{:03}.jpg", st.millis)
                } else {
                    format!("{base}_RAFAGA{:02}.jpg", i + 1)
                };
                p.push_back(ShotMeta { name, date_ms: st.epoch_ms + i as i64 });
            }
        }
    }
}

impl JpegSink for JpegReceiver {
    fn on_jpeg(&self, bytes: Vec<u8>) {
        let meta = self.pending.lock().ok().and_then(|mut p| p.pop_front()).unwrap_or_else(|| {
            let st = Stamp::now();
            ShotMeta { name: format!("IMG_{}_{:03}.jpg", st.file_part(), st.millis), date_ms: st.epoch_ms }
        });
        self.saver.save_photo(meta.name, bytes, meta.date_ms);
        self.bus.send(AppEvent::JpegArrived);
    }
}

/// Recibe los RAW de la cámara y los guarda como DNG con los datos de color del momento.
pub struct RawReceiver {
    saver: Saver,
    pending: Mutex<VecDeque<(String, i64, DngInfo)>>,
}

impl RawReceiver {
    pub fn new(saver: Saver) -> RawReceiver {
        RawReceiver { saver, pending: Mutex::new(VecDeque::new()) }
    }

    pub fn expect(&self, items: Vec<(String, i64, DngInfo)>) {
        if let Ok(mut p) = self.pending.lock() {
            p.clear();
            p.extend(items);
        }
    }
}

impl RawSink for RawReceiver {
    fn on_raw(&self, w: u32, h: u32, data: Vec<u16>) {
        let Some((name, date_ms, mut info)) = self.pending.lock().ok().and_then(|mut p| p.pop_front()) else {
            log::warn!("Llegó un RAW sin foto pendiente; se descarta");
            return;
        };
        // El área activa solo aplica si la imagen trae el borde del sensor.
        if let Some(a) = info.active_area
            && (a[3] > w || a[2] > h)
        {
            info.active_area = None;
        }
        self.saver.save_dng(name, w, h, data, info, date_ms);
    }
}
