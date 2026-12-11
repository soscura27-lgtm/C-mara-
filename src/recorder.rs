//! Grabación de video nativa: la cámara escribe directo en la superficie del codificador
//! (H.264 o H.265 por hardware), el micrófono se lee con AAudio y se codifica en AAC, y todo se
//! junta en un MP4 con AMediaMuxer dentro de DCIM/Lente. Soporta pausa, timelapse y cámara lenta.

use crate::android;
use crate::bus::{AppEvent, Bus};
use crate::settings::VideoKind;
use crate::storage::Stamp;
use jni::objects::GlobalRef;
use ndk_sys as ffi;
use std::collections::VecDeque;
use std::ffi::{CStr, c_void};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const COLOR_FORMAT_SURFACE: i32 = 0x7F00_0789;
const FLAG_KEY_FRAME: u32 = 1;
const FLAG_CODEC_CONFIG: u32 = 2;
const FLAG_EOS: u32 = 4;
const INFO_TRY_AGAIN: isize = -1;
const INFO_FORMAT_CHANGED: isize = -2;
const INFO_BUFFERS_CHANGED: isize = -3;

#[derive(Clone, Debug)]
pub struct RecordCfg {
    pub w: i32,
    pub h: i32,
    pub fps: i32,
    pub hevc: bool,
    pub audio: bool,
    pub kind: VideoKind,
    pub timelapse_factor: u16,
    pub orientation: i32,
    pub clock_boottime: bool,
    /// 0 normal, 1 alta, 2 máxima.
    pub quality: u8,
}

/// Reloj del sistema en la misma base que las marcas de tiempo de la cámara.
pub fn clock_ns(boottime: bool) -> i64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let id = if boottime { libc::CLOCK_BOOTTIME } else { libc::CLOCK_MONOTONIC };
    unsafe { libc::clock_gettime(id, &mut ts) };
    ts.tv_sec * 1_000_000_000 + ts.tv_nsec
}

#[derive(Default)]
pub struct RecCtl {
    stop: AtomicBool,
    paused: AtomicBool,
    pauses: Mutex<Vec<(i64, i64)>>,
    pub bytes: AtomicU64,
    pub frames: AtomicU64,
    /// Nivel del micrófono (0..1000) para el medidor.
    pub level: std::sync::atomic::AtomicU32,
}

impl RecCtl {
    fn pause_offset(&self, ts: i64) -> (i64, bool) {
        let p = self.pauses.lock().map(|p| p.clone()).unwrap_or_default();
        let mut off = 0;
        for (s, e) in p {
            if ts >= e {
                off += e - s;
            } else if ts >= s {
                return (off, true);
            }
        }
        (off, false)
    }
}

struct Codec(*mut ffi::AMediaCodec);
unsafe impl Send for Codec {}
struct Stream(*mut ffi::AAudioStream);
unsafe impl Send for Stream {}
struct Muxer(*mut ffi::AMediaMuxer);
unsafe impl Send for Muxer {}
struct Window(*mut ffi::ANativeWindow);
unsafe impl Send for Window {}

pub struct Recorder {
    window: *mut ffi::ANativeWindow,
    pub ctl: Arc<RecCtl>,
    thread: Option<JoinHandle<()>>,
    pub started: Instant,
    paused_total: Duration,
    paused_at: Option<Instant>,
    pub cfg: RecordCfg,
}

fn fmt_set_str(f: *mut ffi::AMediaFormat, k: &CStr, v: &CStr) {
    unsafe { ffi::AMediaFormat_setString(f, k.as_ptr(), v.as_ptr()) };
}
fn fmt_set_i32(f: *mut ffi::AMediaFormat, k: &CStr, v: i32) {
    unsafe { ffi::AMediaFormat_setInt32(f, k.as_ptr(), v) };
}
fn fmt_set_f32(f: *mut ffi::AMediaFormat, k: &CStr, v: f32) {
    unsafe { ffi::AMediaFormat_setFloat(f, k.as_ptr(), v) };
}

fn bitrate(cfg: &RecordCfg, hevc: bool) -> i32 {
    let px = cfg.w as i64 * cfg.h as i64;
    let base = if px >= 3840 * 2160 {
        48_000_000.0
    } else if px >= 1920 * 1080 {
        17_000_000.0
    } else {
        9_000_000.0
    };
    let fps_k = if cfg.fps >= 60 { 1.5 } else { 1.0 };
    let codec_k = if hevc { 0.65 } else { 1.0 };
    let quality_k: f64 = match cfg.quality {
        1 => 1.6,
        2 => 2.4,
        _ => 1.0,
    };
    (base * fps_k * codec_k * quality_k).min(150_000_000.0) as i32
}

/// Crea y configura el codificador de video con entrada por superficie.
fn video_encoder(cfg: &RecordCfg) -> Result<(*mut ffi::AMediaCodec, bool), String> {
    let tries: &[(bool, bool)] = if cfg.hevc {
        &[(true, true), (true, false), (false, true), (false, false)]
    } else {
        &[(false, true), (false, false)]
    };
    for &(hevc, with_profile) in tries {
        let mime: &CStr = if hevc { c"video/hevc" } else { c"video/avc" };
        let codec = unsafe { ffi::AMediaCodec_createEncoderByType(mime.as_ptr()) };
        if codec.is_null() {
            continue;
        }
        let f = unsafe { ffi::AMediaFormat_new() };
        fmt_set_str(f, c"mime", mime);
        fmt_set_i32(f, c"width", cfg.w);
        fmt_set_i32(f, c"height", cfg.h);
        fmt_set_i32(f, c"color-format", COLOR_FORMAT_SURFACE);
        fmt_set_i32(f, c"bitrate", bitrate(cfg, hevc));
        fmt_set_i32(f, c"frame-rate", cfg.fps);
        fmt_set_i32(f, c"i-frame-interval", 1);
        fmt_set_i32(f, c"priority", 0);
        if with_profile {
            // AVC High (8) o HEVC Main (1): mejor calidad por bit que el perfil básico.
            fmt_set_i32(f, c"profile", if hevc { 1 } else { 8 });
        }
        if cfg.kind == VideoKind::Timelapse {
            fmt_set_f32(f, c"max-fps-to-encoder", 30.0 / cfg.timelapse_factor.max(1) as f32);
        }
        let st =
            unsafe { ffi::AMediaCodec_configure(codec, f, std::ptr::null_mut(), std::ptr::null_mut(), 1) };
        unsafe { ffi::AMediaFormat_delete(f) };
        if st == ffi::media_status_t::AMEDIA_OK {
            return Ok((codec, hevc));
        }
        log::warn!("Codificador {mime:?} perfil {with_profile} rechazado ({})", st.0);
        unsafe { ffi::AMediaCodec_delete(codec) };
    }
    Err("Este equipo no acepta esa resolución de video. Prueba con 1080p.".into())
}

struct Audio {
    stream: *mut ffi::AAudioStream,
    codec: *mut ffi::AMediaCodec,
    rate: i32,
    channels: i32,
}

fn open_audio() -> Option<Audio> {
    unsafe {
        for ch in [2, 1] {
            let mut b: *mut ffi::AAudioStreamBuilder = std::ptr::null_mut();
            if ffi::AAudio_createStreamBuilder(&mut b) != ffi::AAUDIO_OK || b.is_null() {
                return None;
            }
            ffi::AAudioStreamBuilder_setDirection(b, ffi::AAUDIO_DIRECTION_INPUT as i32);
            ffi::AAudioStreamBuilder_setSharingMode(b, ffi::AAUDIO_SHARING_MODE_SHARED as i32);
            ffi::AAudioStreamBuilder_setPerformanceMode(b, ffi::AAUDIO_PERFORMANCE_MODE_NONE as i32);
            ffi::AAudioStreamBuilder_setFormat(b, ffi::AAUDIO_FORMAT_PCM_I16);
            ffi::AAudioStreamBuilder_setSampleRate(b, 48_000);
            ffi::AAudioStreamBuilder_setChannelCount(b, ch);
            ffi::AAudioStreamBuilder_setInputPreset(b, ffi::AAUDIO_INPUT_PRESET_CAMCORDER as i32);
            let mut s: *mut ffi::AAudioStream = std::ptr::null_mut();
            let r = ffi::AAudioStreamBuilder_openStream(b, &mut s);
            ffi::AAudioStreamBuilder_delete(b);
            if r != ffi::AAUDIO_OK || s.is_null() {
                continue;
            }
            if ffi::AAudioStream_getFormat(s) != ffi::AAUDIO_FORMAT_PCM_I16 {
                ffi::AAudioStream_close(s);
                continue;
            }
            let rate = ffi::AAudioStream_getSampleRate(s);
            let channels = ffi::AAudioStream_getChannelCount(s);
            let codec = ffi::AMediaCodec_createEncoderByType(c"audio/mp4a-latm".as_ptr());
            if codec.is_null() {
                ffi::AAudioStream_close(s);
                return None;
            }
            let f = ffi::AMediaFormat_new();
            fmt_set_str(f, c"mime", c"audio/mp4a-latm");
            fmt_set_i32(f, c"sample-rate", rate);
            fmt_set_i32(f, c"channel-count", channels);
            fmt_set_i32(f, c"bitrate", 96_000 * channels);
            fmt_set_i32(f, c"aac-profile", 2);
            fmt_set_i32(f, c"max-input-size", 16 * 1024);
            let st = ffi::AMediaCodec_configure(codec, f, std::ptr::null_mut(), std::ptr::null_mut(), 1);
            ffi::AMediaFormat_delete(f);
            if st != ffi::media_status_t::AMEDIA_OK
                || ffi::AMediaCodec_start(codec) != ffi::media_status_t::AMEDIA_OK
            {
                ffi::AMediaCodec_delete(codec);
                ffi::AAudioStream_close(s);
                continue;
            }
            if ffi::AAudioStream_requestStart(s) != ffi::AAUDIO_OK {
                ffi::AMediaCodec_stop(codec);
                ffi::AMediaCodec_delete(codec);
                ffi::AAudioStream_close(s);
                continue;
            }
            return Some(Audio { stream: s, codec, rate, channels });
        }
        None
    }
}

impl Recorder {
    /// Prepara todo y arranca el hilo. La cámara debe empezar a mandar cuadros a `window()`.
    pub fn start(cfg: RecordCfg, bus: Bus) -> Result<Recorder, String> {
        let stamp = Stamp::now();
        let name = format!("VID_{}.mp4", stamp.file_part());
        let (uri, fd) = android::media_create(true, &name, "video/mp4", stamp.epoch_ms)?;

        let (vcodec, _hevc) = match video_encoder(&cfg) {
            Ok(v) => v,
            Err(e) => {
                android::media_delete(&uri);
                return Err(e);
            }
        };
        let mut window: *mut ffi::ANativeWindow = std::ptr::null_mut();
        let st = unsafe { ffi::AMediaCodec_createInputSurface(vcodec, &mut window) };
        if st != ffi::media_status_t::AMEDIA_OK
            || window.is_null()
            || unsafe { ffi::AMediaCodec_start(vcodec) } != ffi::media_status_t::AMEDIA_OK
        {
            unsafe { ffi::AMediaCodec_delete(vcodec) };
            android::media_delete(&uri);
            return Err("No se pudo iniciar el codificador de video.".into());
        }

        let want_audio =
            cfg.audio && cfg.kind == VideoKind::Normal && android::has_permission(android::RECORD_AUDIO);
        let audio = if want_audio { open_audio() } else { None };
        if want_audio && audio.is_none() {
            bus.send(AppEvent::Info("Grabando sin sonido: el micrófono no respondió.".into()));
        }

        let muxer = unsafe {
            ffi::AMediaMuxer_new(fd.as_raw_fd(), ffi::OutputFormat::AMEDIAMUXER_OUTPUT_FORMAT_MPEG_4)
        };
        if muxer.is_null() {
            unsafe {
                ffi::AMediaCodec_stop(vcodec);
                ffi::AMediaCodec_delete(vcodec);
                ffi::ANativeWindow_release(window);
                if let Some(a) = &audio {
                    ffi::AAudioStream_close(a.stream);
                    ffi::AMediaCodec_stop(a.codec);
                    ffi::AMediaCodec_delete(a.codec);
                }
            }
            android::media_delete(&uri);
            return Err("No se pudo crear el archivo de video.".into());
        }
        unsafe { ffi::AMediaMuxer_setOrientationHint(muxer, cfg.orientation.rem_euclid(360)) };

        let ctl = Arc::new(RecCtl::default());
        let run = Run {
            vcodec: Codec(vcodec),
            audio: audio.map(|a| (Stream(a.stream), Codec(a.codec), a.rate, a.channels)),
            muxer: Muxer(muxer),
            window: Window(window),
            fd,
            uri,
            name,
            ctl: ctl.clone(),
            cfg: cfg.clone(),
            bus,
        };
        let thread = std::thread::Builder::new()
            .name("grabacion".into())
            .spawn(move || run.run())
            .map_err(|e| e.to_string())?;
        Ok(Recorder {
            window,
            ctl,
            thread: Some(thread),
            started: Instant::now(),
            paused_total: Duration::ZERO,
            paused_at: None,
            cfg,
        })
    }

    pub fn window(&self) -> *mut ffi::ANativeWindow {
        self.window
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// Tiempo grabado (sin pausas), ya ajustado a timelapse o cámara lenta.
    pub fn elapsed(&self) -> Duration {
        let now = self.paused_at.unwrap_or_else(Instant::now);
        now.saturating_duration_since(self.started).saturating_sub(self.paused_total)
    }

    pub fn output_duration(&self) -> Duration {
        let e = self.elapsed();
        match self.cfg.kind {
            VideoKind::Timelapse => e / self.cfg.timelapse_factor.max(1) as u32,
            VideoKind::SlowMo => e * (self.cfg.fps.max(30) as u32 / 30),
            VideoKind::Normal => e,
        }
    }

    pub fn pause(&mut self) {
        if self.paused_at.is_some() {
            return;
        }
        let now = clock_ns(self.cfg.clock_boottime);
        if let Ok(mut p) = self.ctl.pauses.lock() {
            p.push((now, i64::MAX));
        }
        self.ctl.paused.store(true, Ordering::Release);
        self.paused_at = Some(Instant::now());
    }

    pub fn resume(&mut self) {
        let Some(at) = self.paused_at.take() else { return };
        let now = clock_ns(self.cfg.clock_boottime);
        if let Ok(mut p) = self.ctl.pauses.lock()
            && let Some(last) = p.last_mut()
        {
            last.1 = now;
        }
        self.ctl.paused.store(false, Ordering::Release);
        self.paused_total += at.elapsed();
    }

    /// Pide terminar. El hilo cierra el archivo y avisa con `RecordingFinished`.
    pub fn stop(&mut self) {
        if self.paused_at.is_some() {
            self.resume();
        }
        self.ctl.stop.store(true, Ordering::Release);
    }

    /// Espera a que termine (solo al cerrar la app).
    pub fn join(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Run {
    vcodec: Codec,
    audio: Option<(Stream, Codec, i32, i32)>,
    muxer: Muxer,
    window: Window,
    fd: OwnedFd,
    uri: GlobalRef,
    name: String,
    ctl: Arc<RecCtl>,
    cfg: RecordCfg,
    bus: Bus,
}

struct Pending {
    audio: bool,
    data: Vec<u8>,
    info: ffi::AMediaCodecBufferInfo,
}

impl Run {
    fn map_video(&self, pts_ns: i64, t0: i64) -> Option<i64> {
        let (off, in_pause) = self.ctl.pause_offset(pts_ns);
        if in_pause {
            return None;
        }
        let rel = (pts_ns - t0 - off).max(0);
        Some(match self.cfg.kind {
            VideoKind::Normal => rel / 1000,
            VideoKind::Timelapse => rel / 1000 / self.cfg.timelapse_factor.max(1) as i64,
            VideoKind::SlowMo => rel / 1000 * (self.cfg.fps.max(30) as i64) / 30,
        })
    }

    #[allow(clippy::while_let_loop)]
    fn run(self) {
        android::attach_thread();
        let vc = self.vcodec.0;
        let mx = self.muxer.0;
        let mut info: ffi::AMediaCodecBufferInfo = unsafe { std::mem::zeroed() };
        let mut v_fmt: Option<*mut ffi::AMediaFormat> = None;
        let mut a_fmt: Option<*mut ffi::AMediaFormat> = None;
        let mut v_track: Option<usize> = None;
        let mut a_track: Option<usize> = None;
        let mut muxing = false;
        let mut pending: Vec<Pending> = Vec::new();
        let mut t0: Option<i64> = None;
        let mut last_v: i64 = -1;
        let mut last_a: i64 = -1;
        let mut v_eos_sent = false;
        let mut v_eos = false;
        let mut a_eos_sent = false;
        let mut a_eos = self.audio.is_none();
        let mut audio_alive = self.audio.is_some();
        let mut stop_at: Option<Instant> = None;
        let mut v_fmt_at: Option<Instant> = None;
        let mut frames_written = 0u64;
        let mut error: Option<String> = None;
        // Audio capturado: (marca de tiempo del primer cuadro, muestras intercaladas).
        let mut pcm: VecDeque<(i64, Vec<i16>)> = VecDeque::new();
        let mut frames_read: i64 = 0;
        let mut last_audio_in: u64 = 0;
        let ch = self.audio.as_ref().map(|a| a.3).unwrap_or(1).max(1) as usize;
        let rate = self.audio.as_ref().map(|a| a.2).unwrap_or(48_000).max(8000) as i64;
        let clock = if self.cfg.clock_boottime { libc::CLOCK_BOOTTIME } else { libc::CLOCK_MONOTONIC };
        let mut read_buf = vec![0i16; 1024 * ch];

        let write = |mx: *mut ffi::AMediaMuxer,
                     track: usize,
                     data: *const u8,
                     info: &ffi::AMediaCodecBufferInfo,
                     ctl: &RecCtl| {
            let st = unsafe { ffi::AMediaMuxer_writeSampleData(mx, track, data, info) };
            if st == ffi::media_status_t::AMEDIA_OK {
                ctl.bytes.fetch_add(info.size.max(0) as u64, Ordering::Relaxed);
            }
            st == ffi::media_status_t::AMEDIA_OK
        };

        loop {
            let mut idle = true;
            if self.ctl.stop.load(Ordering::Acquire) && !v_eos_sent {
                unsafe { ffi::AMediaCodec_signalEndOfInputStream(vc) };
                v_eos_sent = true;
                stop_at = Some(Instant::now());
            }

            // ---- Video
            loop {
                let idx = unsafe { ffi::AMediaCodec_dequeueOutputBuffer(vc, &mut info, 0) };
                if idx == INFO_TRY_AGAIN {
                    break;
                }
                idle = false;
                if idx == INFO_FORMAT_CHANGED {
                    if let Some(old) = v_fmt.take() {
                        unsafe { ffi::AMediaFormat_delete(old) };
                    }
                    v_fmt = Some(unsafe { ffi::AMediaCodec_getOutputFormat(vc) });
                    v_fmt_at = Some(Instant::now());
                    continue;
                }
                if idx == INFO_BUFFERS_CHANGED || idx < 0 {
                    continue;
                }
                let mut size = 0usize;
                let base = unsafe { ffi::AMediaCodec_getOutputBuffer(vc, idx as usize, &mut size) };
                if info.flags & FLAG_EOS != 0 {
                    v_eos = true;
                }
                if info.flags & FLAG_CODEC_CONFIG == 0 && info.size > 0 && !base.is_null() {
                    let pts_ns = info.presentationTimeUs * 1000;
                    let start = *t0.get_or_insert(pts_ns);
                    if let Some(mut out) = self.map_video(pts_ns, start) {
                        if out <= last_v {
                            out = last_v + 1;
                        }
                        last_v = out;
                        let mut i2 = info;
                        i2.presentationTimeUs = out;
                        i2.flags &= FLAG_KEY_FRAME;
                        if muxing {
                            if let Some(t) = v_track {
                                write(mx, t, base, &i2, &self.ctl);
                            }
                        } else {
                            let off = i2.offset.max(0) as usize;
                            let data = unsafe { std::slice::from_raw_parts(base.add(off), i2.size as usize) }
                                .to_vec();
                            i2.offset = 0;
                            pending.push(Pending { audio: false, data, info: i2 });
                        }
                        frames_written += 1;
                        self.ctl.frames.store(frames_written, Ordering::Relaxed);
                    }
                }
                unsafe { ffi::AMediaCodec_releaseOutputBuffer(vc, idx as usize, false) };
                if v_eos {
                    break;
                }
            }

            // ---- Audio: leer micrófono
            if let Some((stream, codec, _, _)) = &self.audio {
                if audio_alive && !a_eos_sent {
                    loop {
                        let n = unsafe {
                            ffi::AAudioStream_read(stream.0, read_buf.as_mut_ptr() as *mut c_void, 1024, 0)
                        };
                        if n < 0 {
                            audio_alive = false;
                            break;
                        }
                        if n == 0 {
                            break;
                        }
                        idle = false;
                        let mut pos = 0i64;
                        let mut time = 0i64;
                        let ts = if unsafe {
                            ffi::AAudioStream_getTimestamp(stream.0, clock, &mut pos, &mut time)
                        } == ffi::AAUDIO_OK
                        {
                            time + (frames_read - pos) * 1_000_000_000 / rate
                        } else {
                            let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
                            unsafe { libc::clock_gettime(clock, &mut now) };
                            now.tv_sec * 1_000_000_000 + now.tv_nsec - n as i64 * 1_000_000_000 / rate
                        };
                        frames_read += n as i64;
                        let peak =
                            read_buf[..n as usize * ch].iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
                        let lvl = (peak as u32 * 1000 / 32768).min(1000);
                        let old = self.ctl.level.load(Ordering::Relaxed);
                        // Sube rápido, baja despacio (como un vúmetro).
                        let new = if lvl > old { lvl } else { old.saturating_sub(25).max(lvl) };
                        self.ctl.level.store(new, Ordering::Relaxed);
                        let (_, in_pause) = self.ctl.pause_offset(ts);
                        if !in_pause && !self.ctl.paused.load(Ordering::Acquire) {
                            pcm.push_back((ts, read_buf[..n as usize * ch].to_vec()));
                        }
                    }
                    // Sin video aún: no guardar más de ~3 s de audio.
                    while pcm.len() > 150 {
                        pcm.pop_front();
                    }
                }

                // ---- Audio: alimentar AAC (cuando ya se sabe el inicio del video)
                if let Some(start) = t0 {
                    // Tirar lo grabado antes del primer cuadro.
                    while let Some((ts, s)) = pcm.front() {
                        let dur = (s.len() / ch) as i64 * 1_000_000_000 / rate;
                        if ts + dur <= start {
                            pcm.pop_front();
                        } else {
                            break;
                        }
                    }
                    loop {
                        let Some((ts, samples)) = pcm.front_mut() else { break };
                        // Recorta lo que quedó antes del inicio del video.
                        if *ts < start {
                            let skip =
                                (((start - *ts) * rate / 1_000_000_000) as usize).min(samples.len() / ch);
                            samples.drain(..skip * ch);
                            *ts += skip as i64 * 1_000_000_000 / rate;
                        }
                        if samples.len() < ch {
                            pcm.pop_front();
                            continue;
                        }
                        let idx = unsafe { ffi::AMediaCodec_dequeueInputBuffer(codec.0, 0) };
                        if idx < 0 {
                            break;
                        }
                        idle = false;
                        let (off, _) = self.ctl.pause_offset(*ts);
                        let pts_us = ((*ts - start - off).max(0) / 1000) as u64;
                        last_audio_in = pts_us;
                        let mut cap = 0usize;
                        let buf = unsafe { ffi::AMediaCodec_getInputBuffer(codec.0, idx as usize, &mut cap) };
                        let frames_fit = (cap / (2 * ch)).min(samples.len() / ch);
                        if buf.is_null() || frames_fit == 0 {
                            unsafe {
                                ffi::AMediaCodec_queueInputBuffer(codec.0, idx as usize, 0, 0, pts_us, 0)
                            };
                            break;
                        }
                        let bytes = frames_fit * ch * 2;
                        unsafe {
                            std::ptr::copy_nonoverlapping(samples.as_ptr() as *const u8, buf, bytes);
                            ffi::AMediaCodec_queueInputBuffer(codec.0, idx as usize, 0, bytes, pts_us, 0);
                        }
                        samples.drain(..frames_fit * ch);
                        *ts += frames_fit as i64 * 1_000_000_000 / rate;
                        if samples.is_empty() {
                            pcm.pop_front();
                        }
                    }
                }
                // Fin del audio cuando el video ya terminó o el micrófono falló.
                if !a_eos_sent && (v_eos || (!audio_alive && stop_at.is_some())) && pcm.is_empty() {
                    let idx = unsafe { ffi::AMediaCodec_dequeueInputBuffer(codec.0, 5_000) };
                    if idx >= 0 {
                        unsafe {
                            ffi::AMediaCodec_queueInputBuffer(
                                codec.0,
                                idx as usize,
                                0,
                                0,
                                last_audio_in,
                                FLAG_EOS,
                            )
                        };
                        a_eos_sent = true;
                    }
                }

                // ---- Audio: sacar AAC
                loop {
                    let idx = unsafe { ffi::AMediaCodec_dequeueOutputBuffer(codec.0, &mut info, 0) };
                    if idx == INFO_TRY_AGAIN {
                        break;
                    }
                    idle = false;
                    if idx == INFO_FORMAT_CHANGED {
                        if let Some(old) = a_fmt.take() {
                            unsafe { ffi::AMediaFormat_delete(old) };
                        }
                        a_fmt = Some(unsafe { ffi::AMediaCodec_getOutputFormat(codec.0) });
                        continue;
                    }
                    if idx < 0 {
                        continue;
                    }
                    let mut size = 0usize;
                    let base = unsafe { ffi::AMediaCodec_getOutputBuffer(codec.0, idx as usize, &mut size) };
                    if info.flags & FLAG_EOS != 0 {
                        a_eos = true;
                    }
                    if info.flags & FLAG_CODEC_CONFIG == 0 && info.size > 0 && !base.is_null() {
                        let mut i2 = info;
                        if i2.presentationTimeUs <= last_a {
                            i2.presentationTimeUs = last_a + 1;
                        }
                        last_a = i2.presentationTimeUs;
                        i2.flags = 0;
                        if muxing {
                            if let Some(t) = a_track {
                                write(mx, t, base, &i2, &self.ctl);
                            }
                        } else {
                            let off = i2.offset.max(0) as usize;
                            let data = unsafe { std::slice::from_raw_parts(base.add(off), i2.size as usize) }
                                .to_vec();
                            i2.offset = 0;
                            pending.push(Pending { audio: true, data, info: i2 });
                        }
                    }
                    unsafe { ffi::AMediaCodec_releaseOutputBuffer(codec.0, idx as usize, false) };
                    if a_eos {
                        break;
                    }
                }
            }

            // ---- Arrancar el MP4 cuando se conocen los formatos
            if !muxing {
                let audio_ready = self.audio.is_none() || a_fmt.is_some();
                let audio_timeout =
                    v_fmt_at.map(|t| t.elapsed() > Duration::from_millis(2500)).unwrap_or(false);
                if let Some(vf) = v_fmt
                    && (audio_ready || audio_timeout || v_eos)
                {
                    let t = unsafe { ffi::AMediaMuxer_addTrack(mx, vf) };
                    if t >= 0 {
                        v_track = Some(t as usize);
                    }
                    if let Some(af) = a_fmt {
                        let t = unsafe { ffi::AMediaMuxer_addTrack(mx, af) };
                        if t >= 0 {
                            a_track = Some(t as usize);
                        }
                    }
                    if v_track.is_some()
                        && unsafe { ffi::AMediaMuxer_start(mx) } == ffi::media_status_t::AMEDIA_OK
                    {
                        muxing = true;
                        for p in pending.drain(..) {
                            let track = if p.audio { a_track } else { v_track };
                            if let Some(t) = track {
                                write(mx, t, p.data.as_ptr(), &p.info, &self.ctl);
                            }
                        }
                    } else {
                        error = Some("No se pudo iniciar el archivo MP4.".into());
                        break;
                    }
                }
            }

            // Listo cuando terminó el video y, si el MP4 lleva audio, también el audio.
            let needs_audio = muxing && a_track.is_some();
            if v_eos && (!needs_audio || a_eos) {
                break;
            }
            if let Some(t) = stop_at
                && t.elapsed() > Duration::from_secs(5)
            {
                log::warn!("La grabación tardó en cerrar; se fuerza el final");
                break;
            }
            if idle {
                std::thread::sleep(Duration::from_millis(3));
            }
        }

        // ---- Cerrar todo
        let mut ok = muxing && frames_written > 0 && error.is_none();
        unsafe {
            if muxing && ffi::AMediaMuxer_stop(mx) != ffi::media_status_t::AMEDIA_OK {
                ok = false;
            }
            ffi::AMediaMuxer_delete(mx);
            ffi::AMediaCodec_stop(vc);
            ffi::AMediaCodec_delete(vc);
            if let Some((stream, codec, _, _)) = &self.audio {
                ffi::AAudioStream_requestStop(stream.0);
                ffi::AAudioStream_close(stream.0);
                ffi::AMediaCodec_stop(codec.0);
                ffi::AMediaCodec_delete(codec.0);
            }
            for f in [v_fmt, a_fmt].into_iter().flatten() {
                ffi::AMediaFormat_delete(f);
            }
            ffi::ANativeWindow_release(self.window.0);
        }
        drop(self.fd);
        if ok {
            match android::media_publish(&self.uri) {
                Ok(()) => {
                    self.bus.send(AppEvent::Saved {
                        uri: self.uri.clone(),
                        mime: "video/mp4",
                        video: true,
                        name: self.name.clone(),
                    });
                    self.bus.send(AppEvent::RecordingFinished { ok: true, message: None });
                }
                Err(e) => {
                    self.bus.send(AppEvent::RecordingFinished {
                        ok: false,
                        message: Some(format!("No se pudo publicar el video: {e}")),
                    });
                }
            }
        } else {
            android::media_delete(&self.uri);
            let msg = error.unwrap_or_else(|| {
                if frames_written == 0 {
                    "El video quedó vacío (muy corto o la cámara no mandó cuadros).".into()
                } else {
                    "No se pudo cerrar el archivo de video.".into()
                }
            });
            self.bus.send(AppEvent::RecordingFinished { ok: false, message: Some(msg) });
        }
    }
}
