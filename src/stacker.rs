//! Hilo del apilado: saca los cuadros YUV de la cámara, los junta con `imaging::Stacker`,
//! comprime a JPEG con el codificador del sistema (AndroidBitmap_compress) y lo guarda.

use crate::bus::{AppEvent, Bus};
use crate::camera::{YuvReader, YuvSink};
use crate::exif::{self, ExifInfo};
use crate::imaging::{FocusStacker, FrameStat, Recipe, Rgba, Stacker, Yuv};
use crate::storage::Saver;
use ndk_sys as ffi;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Cómo se juntan las tomas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackMode {
    /// Misma toma varias veces: menos ruido y más rango.
    Merge,
    /// Distintas distancias de enfoque: todo nítido.
    Focus,
}

pub struct StackJob {
    pub mode: StackMode,
    pub frames: usize,
    pub recipe: Recipe,
    pub exif: ExifInfo,
    pub name: String,
    pub date_ms: i64,
    pub quality: u8,
    pub reader: Arc<YuvReader>,
    /// Tiempo máximo para recibir todas las tomas.
    pub timeout: Duration,
}

/// Recibe avisos de "llegó un cuadro" desde el hilo del lector.
pub struct Tokens {
    tx: Mutex<Sender<()>>,
}

impl YuvSink for Tokens {
    fn on_frame_available(&self) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(());
        }
    }
}

pub struct StackWorker {
    jobs: Sender<StackJob>,
    pub sink: Arc<Tokens>,
    busy: Arc<AtomicBool>,
}

impl StackWorker {
    pub fn spawn(bus: Bus, saver: Saver) -> StackWorker {
        let (jobs_tx, jobs_rx) = channel::<StackJob>();
        let (tok_tx, tok_rx) = channel::<()>();
        let busy = Arc::new(AtomicBool::new(false));
        let b = busy.clone();
        let _ = std::thread::Builder::new()
            .name("apilado".into())
            .spawn(move || worker(jobs_rx, tok_rx, bus, saver, b));
        StackWorker { jobs: jobs_tx, sink: Arc::new(Tokens { tx: Mutex::new(tok_tx) }), busy }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    pub fn submit(&self, job: StackJob) {
        self.busy.store(true, Ordering::Release);
        if self.jobs.send(job).is_err() {
            self.busy.store(false, Ordering::Release);
        }
    }
}

fn copy_image(img: *mut ffi::AImage) -> Option<Yuv> {
    unsafe {
        let (mut w, mut h, mut planes) = (0, 0, 0);
        ffi::AImage_getWidth(img, &mut w);
        ffi::AImage_getHeight(img, &mut h);
        ffi::AImage_getNumberOfPlanes(img, &mut planes);
        if planes < 3 || w <= 0 || h <= 0 {
            return None;
        }
        let mut data = [std::ptr::null_mut::<u8>(); 3];
        let mut len = [0 as c_int; 3];
        let mut row = [0i32; 3];
        let mut pix = [0i32; 3];
        for p in 0..3 {
            if ffi::AImage_getPlaneData(img, p as c_int, &mut data[p], &mut len[p])
                != ffi::media_status_t::AMEDIA_OK
                || data[p].is_null()
            {
                return None;
            }
            ffi::AImage_getPlaneRowStride(img, p as c_int, &mut row[p]);
            ffi::AImage_getPlanePixelStride(img, p as c_int, &mut pix[p]);
        }
        let y = std::slice::from_raw_parts(data[0], len[0] as usize);
        let u = std::slice::from_raw_parts(data[1], len[1] as usize);
        let v = std::slice::from_raw_parts(data[2], len[2] as usize);
        Yuv::from_planes(w as usize, h as usize, y, row[0] as usize, u, v, row[1] as usize, pix[1] as usize)
    }
}

unsafe extern "C" fn write_cb(ctx: *mut c_void, data: *const c_void, size: usize) -> bool {
    let out = unsafe { &mut *(ctx as *mut Vec<u8>) };
    out.extend_from_slice(unsafe { std::slice::from_raw_parts(data as *const u8, size) });
    true
}

/// Comprime RGBA a JPEG con el codificador nativo de Android.
pub fn compress_jpeg(img: &Rgba, quality: u8) -> Option<Vec<u8>> {
    let info = ffi::AndroidBitmapInfo {
        width: img.w as u32,
        height: img.h as u32,
        stride: (img.w * 4) as u32,
        format: ffi::AndroidBitmapFormat::ANDROID_BITMAP_FORMAT_RGBA_8888.0 as i32,
        flags: ffi::ANDROID_BITMAP_FLAGS_ALPHA_OPAQUE,
    };
    let mut out: Vec<u8> = Vec::with_capacity(img.w * img.h / 3);
    let r = unsafe {
        ffi::AndroidBitmap_compress(
            &info,
            ffi::ADataSpace::ADATASPACE_SRGB.0,
            img.data.as_ptr() as *const c_void,
            ffi::AndroidBitmapCompressFormat::ANDROID_BITMAP_COMPRESS_FORMAT_JPEG.0 as i32,
            quality.clamp(50, 100) as i32,
            &mut out as *mut Vec<u8> as *mut c_void,
            Some(write_cb),
        )
    };
    if r == 0 && out.len() > 100 { Some(out) } else { None }
}

fn worker(jobs: Receiver<StackJob>, tokens: Receiver<()>, bus: Bus, saver: Saver, busy: Arc<AtomicBool>) {
    while let Ok(job) = jobs.recv() {
        let ok = run_job(&job, &tokens, &bus, &saver);
        // Deja el lector limpio para la siguiente foto.
        job.reader.drain();
        while tokens.try_recv().is_ok() {}
        busy.store(false, Ordering::Release);
        bus.send(AppEvent::StackFinished { ok });
    }
}

fn run_job(job: &StackJob, tokens: &Receiver<()>, bus: &Bus, saver: &Saver) -> bool {
    let started = Instant::now();
    let mut engine = match job.mode {
        StackMode::Merge => Engine::Merge(Box::new(Stacker::new(job.recipe, job.frames.min(3)))),
        StackMode::Focus => Engine::Focus(Box::new(FocusStacker::new(job.recipe))),
    };
    let mut got = 0usize;
    bus.send(AppEvent::StackProgress { done: 0, total: job.frames });
    while got < job.frames && started.elapsed() < job.timeout {
        match tokens.recv_timeout(Duration::from_millis(150)) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return false,
        }
        // Primero se copian todas las disponibles (rápido) para liberar el lector cuanto antes.
        let mut batch = Vec::new();
        while got + batch.len() < job.frames {
            match job.reader.with_next(copy_image) {
                Some(Some(f)) => batch.push(f),
                Some(None) => continue,
                None => break,
            }
        }
        for f in batch {
            engine.push(f);
            got += 1;
            bus.send(AppEvent::StackProgress { done: got, total: job.frames });
        }
    }
    if got == 0 {
        bus.send(AppEvent::Error("No llegaron las tomas de la cámara. Intenta de nuevo.".into()));
        return false;
    }
    let stats = engine.stats();
    let Some(img) = engine.finish() else { return false };
    log::info!(
        "Apilado: {got} tomas en {:?}; desplazamientos {:?}",
        started.elapsed(),
        stats.iter().map(|s| (s.dx, s.dy)).collect::<Vec<_>>()
    );
    let Some(jpeg) = compress_jpeg(&img, job.quality) else {
        bus.send(AppEvent::Error("No se pudo comprimir la foto.".into()));
        return false;
    };
    drop(img);
    let bytes = exif::insert_exif(&jpeg, &job.exif);
    saver.save_photo(job.name.clone(), bytes, job.date_ms);
    true
}

enum Engine {
    Merge(Box<Stacker>),
    Focus(Box<FocusStacker>),
}

impl Engine {
    fn push(&mut self, f: Yuv) {
        match self {
            Engine::Merge(s) => s.push(f),
            Engine::Focus(s) => s.push(f),
        }
    }
    fn stats(&self) -> Vec<FrameStat> {
        match self {
            Engine::Merge(s) => s.stats.clone(),
            Engine::Focus(s) => s.stats.clone(),
        }
    }
    fn finish(self) -> Option<Rgba> {
        match self {
            Engine::Merge(s) => (*s).finish(),
            Engine::Focus(s) => (*s).finish(),
        }
    }
}
