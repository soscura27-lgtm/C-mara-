//! Cámara nativa con la API Camera2 del NDK (libcamera2ndk), sin Java.
//!
//! - `CamInfo`: lo que sabe hacer cada cámara (tamaños, ISO, enfoque, zoom...).
//! - `CameraCtl`: abre la cámara, arma la sesión (vista previa + foto/YUV/video) y manda pedidos.
//! - Las vistas previas llegan a un `AImageReader` privado cuyo búfer se dibuja directo en la GPU
//!   (cero copias). Las fotos JPEG y los cuadros YUV llegan a sus propios lectores.

use crate::color::{Profile, SensorColor};
use crate::settings::Flash;
use android_activity::AndroidAppWaker;
use ndk_sys as ffi;
use std::collections::VecDeque;
use std::ffi::{CString, c_int, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

macro_rules! tag {
    ($n:ident) => {
        ffi::acamera_metadata_tag::$n.0
    };
}

/// Valores de los enums de metadatos de Camera2 (los mismos de CameraMetadata en Java).
pub mod val {
    pub const CONTROL_MODE_AUTO: u8 = 1;
    pub const AE_MODE_OFF: u8 = 0;
    pub const AE_MODE_ON: u8 = 1;
    pub const AE_MODE_ON_AUTO_FLASH: u8 = 2;
    pub const AE_MODE_ON_ALWAYS_FLASH: u8 = 3;
    pub const AF_MODE_OFF: u8 = 0;
    pub const AF_MODE_AUTO: u8 = 1;
    pub const AF_MODE_MACRO: u8 = 2;
    pub const AF_MODE_CONTINUOUS_VIDEO: u8 = 3;
    pub const AF_MODE_CONTINUOUS_PICTURE: u8 = 4;
    pub const AF_TRIGGER_IDLE: u8 = 0;
    pub const AF_TRIGGER_START: u8 = 1;
    pub const AF_TRIGGER_CANCEL: u8 = 2;
    pub const AE_PRECAPTURE_IDLE: u8 = 0;
    pub const AE_PRECAPTURE_START: u8 = 1;
    pub const AWB_MODE_AUTO: u8 = 1;
    pub const AWB_MODE_INCANDESCENT: u8 = 2;
    pub const AWB_MODE_FLUORESCENT: u8 = 3;
    pub const AWB_MODE_DAYLIGHT: u8 = 5;
    pub const AWB_MODE_CLOUDY_DAYLIGHT: u8 = 6;
    pub const AWB_MODE_SHADE: u8 = 8;
    pub const FLASH_MODE_OFF: u8 = 0;
    pub const FLASH_MODE_TORCH: u8 = 2;
    pub const AE_STATE_CONVERGED: u8 = 2;
    pub const AE_STATE_LOCKED: u8 = 3;
    pub const AE_STATE_FLASH_REQUIRED: u8 = 4;
    pub const AF_STATE_INACTIVE: u8 = 0;
    pub const AF_STATE_PASSIVE_SCAN: u8 = 1;
    pub const AF_STATE_PASSIVE_FOCUSED: u8 = 2;
    pub const AF_STATE_ACTIVE_SCAN: u8 = 3;
    pub const AF_STATE_FOCUSED_LOCKED: u8 = 4;
    pub const AF_STATE_NOT_FOCUSED_LOCKED: u8 = 5;
    pub const AF_STATE_PASSIVE_UNFOCUSED: u8 = 6;
    pub const LENS_FACING_FRONT: u8 = 0;
    pub const LENS_FACING_BACK: u8 = 1;
    pub const NR_FAST: u8 = 1;
    pub const NR_HIGH_QUALITY: u8 = 2;
    pub const NR_MINIMAL: u8 = 3;
    pub const EDGE_FAST: u8 = 1;
    pub const EDGE_HIGH_QUALITY: u8 = 2;
    pub const VSTAB_OFF: u8 = 0;
    pub const VSTAB_ON: u8 = 1;
    /// Android 13+: estabiliza también la vista previa (lo mismo que se graba).
    pub const VSTAB_PREVIEW: u8 = 2;
    pub const OIS_OFF: u8 = 0;
    pub const OIS_ON: u8 = 1;
    pub const CAP_MANUAL_SENSOR: u8 = 1;
    pub const INTENT_PREVIEW: u8 = 1;
    pub const INTENT_STILL: u8 = 2;
    pub const INTENT_RECORD: u8 = 3;
    pub const TS_SOURCE_REALTIME: u8 = 1;
}

pub const FMT_PRIVATE: i32 = 34;
pub const FMT_YUV: i32 = 35;
pub const FMT_JPEG: i32 = 256;
pub const FMT_RAW16: i32 = 32;

/// Matriz 3x3 como fracciones (así la pide Camera2 y así se guarda en DNG).
pub type RatMat = [(i32, i32); 9];

const GPU_SAMPLED: u64 = 1 << 8; // AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE

/// Lectura cómoda de metadatos.
pub struct Meta(pub *const ffi::ACameraMetadata);

impl Meta {
    fn entry(&self, t: u32) -> Option<ffi::ACameraMetadata_const_entry> {
        if self.0.is_null() {
            return None;
        }
        let mut e: ffi::ACameraMetadata_const_entry = unsafe { std::mem::zeroed() };
        let st = unsafe { ffi::ACameraMetadata_getConstEntry(self.0, t, &mut e) };
        if st == ffi::camera_status_t::ACAMERA_OK && e.count > 0 { Some(e) } else { None }
    }
    pub fn u8s(&self, t: u32) -> Vec<u8> {
        self.entry(t)
            .map(|e| unsafe { std::slice::from_raw_parts(e.data.u8_, e.count as usize).to_vec() })
            .unwrap_or_default()
    }
    pub fn i32s(&self, t: u32) -> Vec<i32> {
        self.entry(t)
            .map(|e| unsafe { std::slice::from_raw_parts(e.data.i32_, e.count as usize).to_vec() })
            .unwrap_or_default()
    }
    pub fn i64s(&self, t: u32) -> Vec<i64> {
        self.entry(t)
            .map(|e| unsafe { std::slice::from_raw_parts(e.data.i64_, e.count as usize).to_vec() })
            .unwrap_or_default()
    }
    pub fn f32s(&self, t: u32) -> Vec<f32> {
        self.entry(t)
            .map(|e| unsafe { std::slice::from_raw_parts(e.data.f, e.count as usize).to_vec() })
            .unwrap_or_default()
    }
    pub fn rationals(&self, t: u32) -> Vec<(i32, i32)> {
        self.entry(t)
            .map(|e| unsafe {
                std::slice::from_raw_parts(e.data.r, e.count as usize)
                    .iter()
                    .map(|r| (r.numerator, r.denominator))
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn f64s(&self, t: u32) -> Vec<f64> {
        self.entry(t)
            .map(|e| unsafe { std::slice::from_raw_parts(e.data.d, e.count as usize).to_vec() })
            .unwrap_or_default()
    }
    /// Matriz 3x3 en fracciones, si viene completa.
    pub fn ratmat(&self, t: u32) -> Option<RatMat> {
        let v = self.rationals(t);
        if v.len() == 9 && v.iter().all(|r| r.1 != 0) {
            let mut m = [(0, 1); 9];
            m.copy_from_slice(&v);
            Some(m)
        } else {
            None
        }
    }
    pub fn rational(&self, t: u32) -> Option<f32> {
        self.entry(t).map(|e| {
            let r = unsafe { *e.data.r };
            if r.denominator == 0 { 0.0 } else { r.numerator as f32 / r.denominator as f32 }
        })
    }
    pub fn u8(&self, t: u32) -> Option<u8> {
        self.u8s(t).first().copied()
    }
    pub fn i32(&self, t: u32) -> Option<i32> {
        self.i32s(t).first().copied()
    }
    pub fn i64(&self, t: u32) -> Option<i64> {
        self.i64s(t).first().copied()
    }
    pub fn f32(&self, t: u32) -> Option<f32> {
        self.f32s(t).first().copied()
    }
}

/// Capacidades de una cámara.
#[derive(Clone, Debug)]
pub struct CamInfo {
    pub id: CString,
    pub facing: u8,
    pub orientation: i32,
    pub hw_level: u8,
    pub caps: Vec<u8>,
    pub streams: Vec<(i32, i32, i32)>,
    pub min_durations: Vec<(i32, i32, i32, i64)>,
    pub fps_ranges: Vec<(i32, i32)>,
    pub ae_comp: (i32, i32),
    pub ae_step: f32,
    pub iso: (i32, i32),
    pub exposure: (i64, i64),
    pub max_frame_ns: i64,
    pub min_focus: f32,
    pub af_modes: Vec<u8>,
    pub awb_modes: Vec<u8>,
    pub ae_modes: Vec<u8>,
    pub vstab_modes: Vec<u8>,
    pub ois_modes: Vec<u8>,
    pub nr_modes: Vec<u8>,
    pub edge_modes: Vec<u8>,
    pub flash: bool,
    pub zoom: (f32, f32),
    pub zoom_ratio_api: bool,
    pub active: (i32, i32, i32, i32),
    pub focal: f32,
    pub aperture: f32,
    pub sensor_mm: (f32, f32),
    pub max_regions: (i32, i32, i32),
    pub ts_realtime: bool,
    /// La cámara no venía en la lista oficial (Xiaomi a veces esconde el gran angular o el macro).
    pub hidden: bool,
    pub physical_ids: Vec<String>,
    pub tonemap_curve: bool,
    pub tonemap_points: i32,
    /// Datos del sensor para RAW (DNG) y balance en Kelvin.
    pub cfa: u8,
    pub black_pattern: [i32; 4],
    pub white_level: i32,
    pub pixel_array: (i32, i32),
    pub precorr: (i32, i32, i32, i32),
    pub color1: Option<RatMat>,
    pub color2: Option<RatMat>,
    pub forward1: Option<RatMat>,
    pub forward2: Option<RatMat>,
    pub calib1: Option<RatMat>,
    pub calib2: Option<RatMat>,
    pub illum1: u8,
    pub illum2: u8,
}

pub fn ratmat_f32(m: &RatMat) -> [f32; 9] {
    let mut r = [0.0; 9];
    for (i, (n, d)) in m.iter().enumerate() {
        r[i] = *n as f32 / (*d).max(1) as f32;
    }
    r
}

pub fn f32_ratmat(m: &[f32; 9]) -> RatMat {
    let mut r = [(0, 10_000); 9];
    for (i, v) in m.iter().enumerate() {
        r[i] = ((v * 10_000.0).round() as i32, 10_000);
    }
    r
}

impl CamInfo {
    fn read(id: CString, m: &Meta) -> CamInfo {
        let i32_pairs = |v: Vec<i32>| v.chunks_exact(2).map(|c| (c[0], c[1])).collect::<Vec<_>>();
        let streams = m
            .i32s(tag!(ACAMERA_SCALER_AVAILABLE_STREAM_CONFIGURATIONS))
            .chunks_exact(4)
            .filter(|c| c[3] == 0) // solo salidas
            .map(|c| (c[0], c[1], c[2]))
            .collect();
        let min_durations = m
            .i64s(tag!(ACAMERA_SCALER_AVAILABLE_MIN_FRAME_DURATIONS))
            .chunks_exact(4)
            .map(|c| (c[0] as i32, c[1] as i32, c[2] as i32, c[3]))
            .collect();
        let zr = m.f32s(tag!(ACAMERA_CONTROL_ZOOM_RATIO_RANGE));
        let max_dz = m.f32(tag!(ACAMERA_SCALER_AVAILABLE_MAX_DIGITAL_ZOOM)).unwrap_or(1.0).max(1.0);
        let (zoom, zoom_ratio_api) = if zr.len() == 2 && zr[1] >= zr[0] && zr[1] > 0.0 {
            ((zr[0].max(0.1), zr[1]), true)
        } else {
            ((1.0, max_dz), false)
        };
        let act = m.i32s(tag!(ACAMERA_SENSOR_INFO_ACTIVE_ARRAY_SIZE));
        let active = if act.len() == 4 { (act[0], act[1], act[2], act[3]) } else { (0, 0, 4000, 3000) };
        let comp = m.i32s(tag!(ACAMERA_CONTROL_AE_COMPENSATION_RANGE));
        let iso = m.i32s(tag!(ACAMERA_SENSOR_INFO_SENSITIVITY_RANGE));
        let exp = m.i64s(tag!(ACAMERA_SENSOR_INFO_EXPOSURE_TIME_RANGE));
        let phys = m.f32s(tag!(ACAMERA_SENSOR_INFO_PHYSICAL_SIZE));
        let regions = m.i32s(tag!(ACAMERA_CONTROL_MAX_REGIONS));
        CamInfo {
            id,
            facing: m.u8(tag!(ACAMERA_LENS_FACING)).unwrap_or(val::LENS_FACING_BACK),
            orientation: m.i32(tag!(ACAMERA_SENSOR_ORIENTATION)).unwrap_or(90),
            hw_level: m.u8(tag!(ACAMERA_INFO_SUPPORTED_HARDWARE_LEVEL)).unwrap_or(2),
            caps: m.u8s(tag!(ACAMERA_REQUEST_AVAILABLE_CAPABILITIES)),
            streams,
            min_durations,
            fps_ranges: i32_pairs(m.i32s(tag!(ACAMERA_CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES))),
            ae_comp: if comp.len() == 2 { (comp[0], comp[1]) } else { (0, 0) },
            ae_step: m.rational(tag!(ACAMERA_CONTROL_AE_COMPENSATION_STEP)).unwrap_or(1.0 / 3.0),
            iso: if iso.len() == 2 { (iso[0], iso[1]) } else { (100, 1600) },
            exposure: if exp.len() == 2 { (exp[0], exp[1]) } else { (100_000, 100_000_000) },
            max_frame_ns: m.i64(tag!(ACAMERA_SENSOR_INFO_MAX_FRAME_DURATION)).unwrap_or(200_000_000),
            min_focus: m.f32(tag!(ACAMERA_LENS_INFO_MINIMUM_FOCUS_DISTANCE)).unwrap_or(0.0),
            af_modes: m.u8s(tag!(ACAMERA_CONTROL_AF_AVAILABLE_MODES)),
            awb_modes: m.u8s(tag!(ACAMERA_CONTROL_AWB_AVAILABLE_MODES)),
            ae_modes: m.u8s(tag!(ACAMERA_CONTROL_AE_AVAILABLE_MODES)),
            vstab_modes: m.u8s(tag!(ACAMERA_CONTROL_AVAILABLE_VIDEO_STABILIZATION_MODES)),
            ois_modes: m.u8s(tag!(ACAMERA_LENS_INFO_AVAILABLE_OPTICAL_STABILIZATION)),
            nr_modes: m.u8s(tag!(ACAMERA_NOISE_REDUCTION_AVAILABLE_NOISE_REDUCTION_MODES)),
            edge_modes: m.u8s(tag!(ACAMERA_EDGE_AVAILABLE_EDGE_MODES)),
            flash: m.u8(tag!(ACAMERA_FLASH_INFO_AVAILABLE)).unwrap_or(0) == 1,
            zoom,
            zoom_ratio_api,
            active,
            focal: m.f32(tag!(ACAMERA_LENS_INFO_AVAILABLE_FOCAL_LENGTHS)).unwrap_or(4.0),
            aperture: m.f32(tag!(ACAMERA_LENS_INFO_AVAILABLE_APERTURES)).unwrap_or(1.8),
            sensor_mm: if phys.len() == 2 { (phys[0], phys[1]) } else { (6.4, 4.8) },
            max_regions: if regions.len() == 3 { (regions[0], regions[1], regions[2]) } else { (0, 0, 0) },
            ts_realtime: m.u8(tag!(ACAMERA_SENSOR_INFO_TIMESTAMP_SOURCE)) == Some(val::TS_SOURCE_REALTIME),
            hidden: false,
            physical_ids: {
                // Lista de IDs separados por '\0'.
                let raw = m.u8s(tag!(ACAMERA_LOGICAL_MULTI_CAMERA_PHYSICAL_IDS));
                raw.split(|b| *b == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .collect()
            },
            tonemap_curve: m.u8s(tag!(ACAMERA_TONEMAP_AVAILABLE_TONE_MAP_MODES)).contains(&0),
            tonemap_points: m.i32(tag!(ACAMERA_TONEMAP_MAX_CURVE_POINTS)).unwrap_or(0),
            cfa: m.u8(tag!(ACAMERA_SENSOR_INFO_COLOR_FILTER_ARRANGEMENT)).unwrap_or(0),
            black_pattern: {
                let b = m.i32s(tag!(ACAMERA_SENSOR_BLACK_LEVEL_PATTERN));
                if b.len() == 4 { [b[0], b[1], b[2], b[3]] } else { [64; 4] }
            },
            white_level: m.i32(tag!(ACAMERA_SENSOR_INFO_WHITE_LEVEL)).unwrap_or(1023),
            pixel_array: {
                let p = m.i32s(tag!(ACAMERA_SENSOR_INFO_PIXEL_ARRAY_SIZE));
                if p.len() == 2 { (p[0], p[1]) } else { (0, 0) }
            },
            precorr: {
                let p = m.i32s(tag!(ACAMERA_SENSOR_INFO_PRE_CORRECTION_ACTIVE_ARRAY_SIZE));
                if p.len() == 4 { (p[0], p[1], p[2], p[3]) } else { (0, 0, 0, 0) }
            },
            color1: m.ratmat(tag!(ACAMERA_SENSOR_COLOR_TRANSFORM1)),
            color2: m.ratmat(tag!(ACAMERA_SENSOR_COLOR_TRANSFORM2)),
            forward1: m.ratmat(tag!(ACAMERA_SENSOR_FORWARD_MATRIX1)),
            forward2: m.ratmat(tag!(ACAMERA_SENSOR_FORWARD_MATRIX2)),
            calib1: m.ratmat(tag!(ACAMERA_SENSOR_CALIBRATION_TRANSFORM1)),
            calib2: m.ratmat(tag!(ACAMERA_SENSOR_CALIBRATION_TRANSFORM2)),
            illum1: m.u8(tag!(ACAMERA_SENSOR_REFERENCE_ILLUMINANT1)).unwrap_or(21),
            illum2: m.u8(tag!(ACAMERA_SENSOR_REFERENCE_ILLUMINANT2)).unwrap_or(0),
        }
    }

    /// Control manual de color (balance en Kelvin, ganancias propias).
    pub fn manual_color(&self) -> bool {
        self.caps.contains(&2) && self.awb_modes.contains(&0)
    }

    /// RAW (DNG) disponible.
    pub fn raw_size(&self) -> Option<(i32, i32)> {
        if !self.caps.contains(&3) {
            return None;
        }
        // Sin pasar de ~52 MP: un RAW de 200 MP pesa 400 MB en memoria.
        self.sizes(FMT_RAW16).into_iter().find(|s| (s.0 as i64 * s.1 as i64) <= 52_000_000)
    }

    pub fn sensor_color(&self) -> SensorColor {
        SensorColor {
            color1: self.color1.as_ref().map(ratmat_f32),
            color2: self.color2.as_ref().map(ratmat_f32),
            forward1: self.forward1.as_ref().map(ratmat_f32),
            forward2: self.forward2.as_ref().map(ratmat_f32),
            calib1: self.calib1.as_ref().map(ratmat_f32),
            calib2: self.calib2.as_ref().map(ratmat_f32),
            illum1: self.illum1,
            illum2: self.illum2,
        }
    }

    /// Nombre de la lente para mostrar.
    pub fn lens_kind(&self, main_fov: f32) -> &'static str {
        if self.is_front() {
            return "Frontal";
        }
        let mp = self.sizes(FMT_JPEG).first().map(|s| s.0 as f32 * s.1 as f32 / 1e6).unwrap_or(0.0);
        let factor = (main_fov / 2.0).tan() / (self.fov() / 2.0).tan();
        if mp > 0.0 && mp < 5.5 && self.min_focus == 0.0 {
            "Macro"
        } else if factor < 0.85 {
            "Gran angular"
        } else if factor > 1.6 {
            "Teleobjetivo"
        } else {
            "Principal"
        }
    }

    pub fn manual_sensor(&self) -> bool {
        self.caps.contains(&val::CAP_MANUAL_SENSOR)
    }

    pub fn is_front(&self) -> bool {
        self.facing == val::LENS_FACING_FRONT
    }

    pub fn has_autofocus(&self) -> bool {
        self.min_focus > 0.0 && self.af_modes.iter().any(|m| *m != val::AF_MODE_OFF)
    }

    pub fn can_manual_focus(&self) -> bool {
        self.min_focus > 0.0 && self.manual_sensor()
    }

    pub fn sizes(&self, fmt: i32) -> Vec<(i32, i32)> {
        let mut v: Vec<(i32, i32)> = self.streams.iter().filter(|s| s.0 == fmt).map(|s| (s.1, s.2)).collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.0 as i64 * s.1 as i64));
        v.dedup();
        v
    }

    /// El tamaño más grande con la proporción pedida dentro de los límites.
    pub fn pick_size(
        &self,
        fmt: i32,
        aspect: f32,
        max_w: i32,
        max_h: i32,
        max_area: i64,
    ) -> Option<(i32, i32)> {
        let sizes = self.sizes(fmt);
        let fits = |s: &&(i32, i32)| s.0 <= max_w && s.1 <= max_h && (s.0 as i64 * s.1 as i64) <= max_area;
        sizes
            .iter()
            .filter(fits)
            .find(|s| ((s.0 as f32 / s.1 as f32) - aspect).abs() < 0.02)
            .or_else(|| sizes.iter().find(fits))
            .copied()
    }

    pub fn min_frame_ns(&self, fmt: i32, w: i32, h: i32) -> i64 {
        self.min_durations
            .iter()
            .find(|d| d.0 == fmt && d.1 == w && d.2 == h)
            .map(|d| d.3)
            .unwrap_or(33_333_333)
    }

    /// ¿Puede grabar a `fps` cuadros por segundo en ese tamaño sin sesión especial?
    pub fn supports_fps(&self, w: i32, h: i32, fps: i32) -> bool {
        let frame_ok = self.min_frame_ns(FMT_PRIVATE, w, h) <= 1_000_000_000 / fps as i64 + 100_000;
        frame_ok && self.fps_ranges.iter().any(|r| r.1 >= fps && r.0 <= fps)
    }

    /// Rango de cuadros por segundo para video: fijo (fluido) o con mínimo bajo (de noche).
    pub fn fps_range(&self, fps: i32, low_light: bool) -> Option<(i32, i32)> {
        if low_light {
            self.fps_ranges.iter().filter(|r| r.1 == fps).min_by_key(|r| r.0).copied()
        } else {
            self.fps_ranges
                .iter()
                .find(|r| r.0 == fps && r.1 == fps)
                .or_else(|| self.fps_ranges.iter().filter(|r| r.1 == fps).max_by_key(|r| r.0))
                .copied()
        }
    }

    /// Campo de visión horizontal en radianes (para ordenar lentes).
    pub fn fov(&self) -> f32 {
        let w = self.sensor_mm.0.max(self.sensor_mm.1);
        2.0 * (w / (2.0 * self.focal.max(0.1))).atan()
    }
}

/// Lo último que reportó la cámara (para mostrar ISO, velocidad, enfoque...).
#[derive(Clone, Copy, Debug, Default)]
pub struct Live {
    pub awb_gains: Option<[f32; 4]>,
    pub cc_transform: Option<RatMat>,
    pub neutral: Option<[(i32, i32); 3]>,
    pub dyn_black: Option<[f32; 4]>,
    pub dyn_white: i32,
    pub noise: [f64; 8],
    pub noise_len: u8,
    pub lens_moving: bool,
    /// Tiempo entre la primera y la última fila del sensor (obturador de cortina).
    pub rs_skew: i64,
    /// Cuántos disparos de enfoque / medición de flash ya confirmó la cámara en sus resultados.
    pub af_triggers: u32,
    pub ae_triggers: u32,
    pub ae_state: u8,
    pub af_state: u8,
    pub exposure_ns: i64,
    pub iso: i32,
    pub focus_dist: f32,
    pub aperture: f32,
    pub focal: f32,
    pub frame_ns: i64,
    pub seq: u64,
}

pub struct Shared {
    pub waker: AndroidAppWaker,
    pub preview_frames: AtomicU64,
    pub live: Mutex<Live>,
    pub device_error: Mutex<Option<String>>,
    pub failures: AtomicU32,
}

impl Shared {
    pub fn new(waker: AndroidAppWaker) -> Arc<Shared> {
        Arc::new(Shared {
            waker,
            preview_frames: AtomicU64::new(0),
            live: Mutex::new(Live::default()),
            device_error: Mutex::new(None),
            failures: AtomicU32::new(0),
        })
    }
}

// ------------------------------------------------------------------ Callbacks de la cámara

unsafe extern "C" fn on_disconnected(ctx: *mut c_void, _dev: *mut ffi::ACameraDevice) {
    let sh = unsafe { &*(ctx as *const Shared) };
    if let Ok(mut e) = sh.device_error.lock() {
        *e = Some("La cámara se desconectó (tal vez otra app la está usando).".into());
    }
    sh.waker.wake();
}

unsafe extern "C" fn on_device_error(ctx: *mut c_void, _dev: *mut ffi::ACameraDevice, err: c_int) {
    let sh = unsafe { &*(ctx as *const Shared) };
    let msg = match err {
        1 => "La cámara está en uso por otra app.",
        2 => "Se abrieron demasiadas cámaras a la vez.",
        3 => "La cámara está bloqueada por una política del sistema.",
        4 => "La cámara tuvo un error y se va a reabrir.",
        _ => "La cámara falló; reintentando.",
    };
    if let Ok(mut e) = sh.device_error.lock() {
        *e = Some(msg.into());
    }
    sh.waker.wake();
}

unsafe extern "C" fn on_capture_completed(
    ctx: *mut c_void,
    _s: *mut ffi::ACameraCaptureSession,
    _r: *mut ffi::ACaptureRequest,
    result: *const ffi::ACameraMetadata,
) {
    let sh = unsafe { &*(ctx as *const Shared) };
    let m = Meta(result);
    if let Ok(mut l) = sh.live.lock() {
        if let Some(v) = m.u8(tag!(ACAMERA_CONTROL_AE_STATE)) {
            l.ae_state = v;
        }
        if let Some(v) = m.u8(tag!(ACAMERA_CONTROL_AF_STATE)) {
            l.af_state = v;
        }
        if m.u8(tag!(ACAMERA_CONTROL_AF_TRIGGER)) == Some(val::AF_TRIGGER_START) {
            l.af_triggers = l.af_triggers.wrapping_add(1);
        }
        if m.u8(tag!(ACAMERA_CONTROL_AE_PRECAPTURE_TRIGGER)) == Some(val::AE_PRECAPTURE_START) {
            l.ae_triggers = l.ae_triggers.wrapping_add(1);
        }
        if let Some(v) = m.i64(tag!(ACAMERA_SENSOR_EXPOSURE_TIME)) {
            l.exposure_ns = v;
        }
        if let Some(v) = m.i32(tag!(ACAMERA_SENSOR_SENSITIVITY)) {
            l.iso = v;
        }
        if let Some(v) = m.f32(tag!(ACAMERA_LENS_FOCUS_DISTANCE)) {
            l.focus_dist = v;
        }
        if let Some(v) = m.f32(tag!(ACAMERA_LENS_APERTURE)) {
            l.aperture = v;
        }
        if let Some(v) = m.f32(tag!(ACAMERA_LENS_FOCAL_LENGTH)) {
            l.focal = v;
        }
        if let Some(v) = m.i64(tag!(ACAMERA_SENSOR_FRAME_DURATION)) {
            l.frame_ns = v;
        }
        l.lens_moving = m.u8(tag!(ACAMERA_LENS_STATE)) == Some(1);
        if let Some(v) = m.i64(tag!(ACAMERA_SENSOR_ROLLING_SHUTTER_SKEW)) {
            l.rs_skew = v;
        }
        // Solo guardar el balance cuando lo decidió la cámara (no el que pusimos a mano).
        if m.u8(tag!(ACAMERA_CONTROL_AWB_MODE)) == Some(val::AWB_MODE_AUTO) {
            let g = m.f32s(tag!(ACAMERA_COLOR_CORRECTION_GAINS));
            if g.len() == 4 && g.iter().all(|v| *v > 0.0) {
                l.awb_gains = Some([g[0], g[1], g[2], g[3]]);
            }
            if let Some(t) = m.ratmat(tag!(ACAMERA_COLOR_CORRECTION_TRANSFORM)) {
                l.cc_transform = Some(t);
            }
        }
        let n = m.rationals(tag!(ACAMERA_SENSOR_NEUTRAL_COLOR_POINT));
        if n.len() == 3 {
            l.neutral = Some([n[0], n[1], n[2]]);
        }
        let b = m.f32s(tag!(ACAMERA_SENSOR_DYNAMIC_BLACK_LEVEL));
        if b.len() == 4 {
            l.dyn_black = Some([b[0], b[1], b[2], b[3]]);
        }
        if let Some(w) = m.i32(tag!(ACAMERA_SENSOR_DYNAMIC_WHITE_LEVEL)) {
            l.dyn_white = w;
        }
        let np = m.f64s(tag!(ACAMERA_SENSOR_NOISE_PROFILE));
        if !np.is_empty() {
            let k = np.len().min(8);
            l.noise[..k].copy_from_slice(&np[..k]);
            l.noise_len = k as u8;
        }
        l.seq = l.seq.wrapping_add(1);
    }
}

unsafe extern "C" fn on_capture_failed(
    ctx: *mut c_void,
    _s: *mut ffi::ACameraCaptureSession,
    _r: *mut ffi::ACaptureRequest,
    _f: *mut ffi::ACameraCaptureFailure,
) {
    let sh = unsafe { &*(ctx as *const Shared) };
    sh.failures.fetch_add(1, Ordering::Relaxed);
}

struct SessionFlags {
    closed: AtomicBool,
}

unsafe extern "C" fn on_session_closed(ctx: *mut c_void, _s: *mut ffi::ACameraCaptureSession) {
    let f = unsafe { &*(ctx as *const SessionFlags) };
    f.closed.store(true, Ordering::Release);
}

unsafe extern "C" fn on_session_noop(_ctx: *mut c_void, _s: *mut ffi::ACameraCaptureSession) {}

unsafe extern "C" fn on_preview_image(ctx: *mut c_void, _reader: *mut ffi::AImageReader) {
    let sh = unsafe { &*(ctx as *const Shared) };
    sh.preview_frames.fetch_add(1, Ordering::Release);
    sh.waker.wake();
}

// ------------------------------------------------------------------ Lectores de imagen

/// Quien recibe las fotos JPEG (se llama en el hilo del lector).
pub trait JpegSink: Send + Sync {
    fn on_jpeg(&self, bytes: Vec<u8>);
}

/// Quien recibe los cuadros YUV: solo se le avisa; él mismo los saca del lector.
pub trait YuvSink: Send + Sync {
    fn on_frame_available(&self);
}

/// Quien recibe los RAW: ancho, alto y muestras de 16 bits ya compactadas.
pub trait RawSink: Send + Sync {
    fn on_raw(&self, w: u32, h: u32, data: Vec<u16>);
}

/// Los tres receptores de imágenes de una sesión.
#[derive(Clone)]
pub struct Sinks {
    pub jpeg: Arc<dyn JpegSink>,
    pub yuv: Arc<dyn YuvSink>,
    pub raw: Arc<dyn RawSink>,
}

struct JpegCtx(Arc<dyn JpegSink>);
struct YuvCtx(Arc<dyn YuvSink>);
struct RawCtx(Arc<dyn RawSink>);

unsafe extern "C" fn on_raw_image(ctx: *mut c_void, reader: *mut ffi::AImageReader) {
    let c = unsafe { &*(ctx as *const RawCtx) };
    loop {
        let mut img: *mut ffi::AImage = null_mut();
        if unsafe { ffi::AImageReader_acquireNextImage(reader, &mut img) } != ffi::media_status_t::AMEDIA_OK
            || img.is_null()
        {
            break;
        }
        let copied = unsafe {
            let (mut w, mut h, mut row, mut pix) = (0, 0, 0, 0);
            let mut data: *mut u8 = null_mut();
            let mut len: c_int = 0;
            ffi::AImage_getWidth(img, &mut w);
            ffi::AImage_getHeight(img, &mut h);
            ffi::AImage_getPlaneRowStride(img, 0, &mut row);
            ffi::AImage_getPlanePixelStride(img, 0, &mut pix);
            let ok = ffi::AImage_getPlaneData(img, 0, &mut data, &mut len) == ffi::media_status_t::AMEDIA_OK;
            if ok
                && !data.is_null()
                && w > 0
                && h > 0
                && pix == 2
                && (row as i64 * (h as i64 - 1) + w as i64 * 2) <= len as i64
            {
                let src = std::slice::from_raw_parts(data, len as usize);
                let mut out = Vec::with_capacity((w * h) as usize);
                for y in 0..h as usize {
                    let r = &src[y * row as usize..y * row as usize + w as usize * 2];
                    out.extend(r.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])));
                }
                Some((w as u32, h as u32, out))
            } else {
                None
            }
        };
        unsafe { ffi::AImage_delete(img) };
        if let Some((w, h, d)) = copied {
            c.0.on_raw(w, h, d);
        }
    }
}

unsafe extern "C" fn on_jpeg_image(ctx: *mut c_void, reader: *mut ffi::AImageReader) {
    let c = unsafe { &*(ctx as *const JpegCtx) };
    loop {
        let mut img: *mut ffi::AImage = null_mut();
        let st = unsafe { ffi::AImageReader_acquireNextImage(reader, &mut img) };
        if st != ffi::media_status_t::AMEDIA_OK || img.is_null() {
            break;
        }
        let mut data: *mut u8 = null_mut();
        let mut len: c_int = 0;
        let ok = unsafe { ffi::AImage_getPlaneData(img, 0, &mut data, &mut len) };
        let bytes = if ok == ffi::media_status_t::AMEDIA_OK && !data.is_null() && len > 0 {
            let all = unsafe { std::slice::from_raw_parts(data, len as usize) };
            // El búfer BLOB puede traer relleno: cortar en el final real del JPEG (FFD9).
            let end = all.windows(2).rposition(|w| w == [0xFF, 0xD9]).map(|p| p + 2).unwrap_or(all.len());
            Some(all[..end].to_vec())
        } else {
            None
        };
        unsafe { ffi::AImage_delete(img) };
        if let Some(b) = bytes {
            c.0.on_jpeg(b);
        }
    }
}

unsafe extern "C" fn on_yuv_image(ctx: *mut c_void, _reader: *mut ffi::AImageReader) {
    let c = unsafe { &*(ctx as *const YuvCtx) };
    c.0.on_frame_available();
}

/// Lector YUV compartido con el hilo del apilado. El candado evita que se borre mientras se usa.
pub struct YuvReader {
    ptr: Mutex<usize>,
}

impl YuvReader {
    /// Saca la siguiente imagen y llama a `f` con ella (dentro del candado). Regresa `None` si no hay.
    pub fn with_next<R>(&self, f: impl FnOnce(*mut ffi::AImage) -> R) -> Option<R> {
        let guard = self.ptr.lock().ok()?;
        let reader = *guard as *mut ffi::AImageReader;
        if reader.is_null() {
            return None;
        }
        let mut img: *mut ffi::AImage = null_mut();
        let st = unsafe { ffi::AImageReader_acquireNextImage(reader, &mut img) };
        if st != ffi::media_status_t::AMEDIA_OK || img.is_null() {
            return None;
        }
        let r = f(img);
        unsafe { ffi::AImage_delete(img) };
        Some(r)
    }

    /// Tira todas las imágenes pendientes.
    pub fn drain(&self) {
        while self.with_next(|_| ()).is_some() {}
    }
}

/// Una salida de la sesión (lector de imágenes o superficie del codificador de video).
struct Output {
    reader: *mut ffi::AImageReader,
    window: *mut ffi::ANativeWindow,
    release_window: bool,
    sess_out: *mut ffi::ACaptureSessionOutput,
    target: *mut ffi::ACameraOutputTarget,
    _jpeg: Option<Box<JpegCtx>>,
    _yuv: Option<Box<YuvCtx>>,
    _raw: Option<Box<RawCtx>>,
    yuv_handle: Option<Arc<YuvReader>>,
}

impl Output {
    fn reader(w: i32, h: i32, fmt: i32, usage: Option<u64>, max_images: i32) -> Result<Output, String> {
        let mut reader: *mut ffi::AImageReader = null_mut();
        let st = unsafe {
            match usage {
                Some(u) => ffi::AImageReader_newWithUsage(w, h, fmt, u, max_images, &mut reader),
                None => ffi::AImageReader_new(w, h, fmt, max_images, &mut reader),
            }
        };
        if st != ffi::media_status_t::AMEDIA_OK || reader.is_null() {
            return Err(format!("No se pudo crear el lector {w}x{h} ({})", st.0));
        }
        let mut window: *mut ffi::ANativeWindow = null_mut();
        unsafe { ffi::AImageReader_getWindow(reader, &mut window) };
        let mut o = Output {
            reader,
            window,
            release_window: false,
            sess_out: null_mut(),
            target: null_mut(),
            _jpeg: None,
            _yuv: None,
            _raw: None,
            yuv_handle: None,
        };
        o.make_targets()?;
        Ok(o)
    }

    fn window(window: *mut ffi::ANativeWindow) -> Result<Output, String> {
        unsafe { ffi::ANativeWindow_acquire(window) };
        let mut o = Output {
            reader: null_mut(),
            window,
            release_window: true,
            sess_out: null_mut(),
            target: null_mut(),
            _jpeg: None,
            _yuv: None,
            _raw: None,
            yuv_handle: None,
        };
        o.make_targets()?;
        Ok(o)
    }

    fn make_targets(&mut self) -> Result<(), String> {
        unsafe {
            if ffi::ACaptureSessionOutput_create(self.window, &mut self.sess_out)
                != ffi::camera_status_t::ACAMERA_OK
                || ffi::ACameraOutputTarget_create(self.window, &mut self.target)
                    != ffi::camera_status_t::ACAMERA_OK
            {
                return Err("No se pudo preparar la salida de la cámara".into());
            }
        }
        Ok(())
    }

    /// Libera todo. Solo con la sesión ya cerrada.
    unsafe fn free(&mut self) {
        unsafe {
            if let Some(h) = &self.yuv_handle
                && let Ok(mut p) = h.ptr.lock()
            {
                *p = 0;
            }
            if !self.target.is_null() {
                ffi::ACameraOutputTarget_free(self.target);
                self.target = null_mut();
            }
            if !self.sess_out.is_null() {
                ffi::ACaptureSessionOutput_free(self.sess_out);
                self.sess_out = null_mut();
            }
            if !self.reader.is_null() {
                ffi::AImageReader_delete(self.reader);
                self.reader = null_mut();
            }
            if self.release_window && !self.window.is_null() {
                ffi::ANativeWindow_release(self.window);
            }
            self.window = null_mut();
        }
    }
}

/// Qué recibe la sesión además de la vista previa.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Still {
    None,
    Jpeg(i32, i32),
    Yuv(i32, i32),
}

pub struct PipelineCfg {
    pub preview: (i32, i32),
    pub still: Still,
    /// Superficie de entrada del codificador de video (se adquiere una referencia propia).
    pub encoder: Option<*mut ffi::ANativeWindow>,
    /// Tamaño del RAW (si se van a guardar DNG).
    pub raw: Option<(i32, i32)>,
}

struct Bundle {
    session: *mut ffi::ACameraCaptureSession,
    container: *mut ffi::ACaptureSessionOutputContainer,
    outputs: Vec<Output>,
    preview_idx: usize,
    still_idx: Option<usize>,
    encoder_idx: Option<usize>,
    raw_idx: Option<usize>,
    flags: Arc<SessionFlags>,
    _state_cb: Box<ffi::ACameraCaptureSession_stateCallbacks>,
    held: VecDeque<*mut ffi::AImage>,
}

impl Bundle {
    /// Avisa a la cámara que ya no usaremos esta sesión (su objeto se destruye después).
    unsafe fn close_session(&mut self) {
        if !self.session.is_null() {
            unsafe {
                ffi::ACameraCaptureSession_stopRepeating(self.session);
                ffi::ACameraCaptureSession_close(self.session);
            }
            self.session = null_mut();
        }
    }

    /// Libera lectores y salidas. Si la sesión todavía no confirmó su cierre, se deja viva la
    /// pequeña estructura que recibe ese aviso para que el sistema no escriba en memoria liberada.
    unsafe fn free(&mut self) {
        if !self.flags.closed.load(Ordering::Acquire) {
            let _ = Arc::into_raw(self.flags.clone());
        }
        unsafe {
            for img in self.held.drain(..) {
                ffi::AImage_delete(img);
            }
            for o in self.outputs.iter_mut() {
                o.free();
            }
            if !self.container.is_null() {
                ffi::ACaptureSessionOutputContainer_free(self.container);
                self.container = null_mut();
            }
        }
    }
}

/// Para qué es un pedido: decide plantilla y destinos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Preview,
    Record,
    Still,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Af {
    Continuous,
    /// Enfoque por toque: un disparo y se queda quieto.
    Single,
    /// Distancia en dioptrías (0 = infinito).
    Manual(f32),
}

/// Ajustes que se le piden a la cámara.
#[derive(Clone, Debug, PartialEq)]
pub struct Controls {
    pub af: Af,
    pub point: Option<(f32, f32)>,
    pub ae_lock: bool,
    pub awb_lock: bool,
    pub ev: i32,
    pub manual: Option<(i64, i32)>,
    pub awb: u8,
    pub flash: Flash,
    pub zoom: f32,
    pub fps: Option<(i32, i32)>,
    /// Estabilización de la cámara: 0 apagada, 1 al grabar, 2 también en la vista previa.
    pub vstab: u8,
    /// Estabilización óptica (si se puede apagar; si no, siempre va encendida).
    pub ois: bool,
    pub high_quality: bool,
    pub minimal_nr: bool,
    pub jpeg_orientation: i32,
    pub jpeg_quality: u8,
    pub af_trigger: u8,
    pub ae_trigger: u8,
    pub preview_aspect: f32,
    /// Balance de blancos propio: ganancias y matriz (requiere control manual de color).
    pub wb_manual: Option<([f32; 4], RatMat)>,
    pub profile: Profile,
    /// En fotos: guardar también RAW.
    pub raw: bool,
    /// Enfoque por toque en modo macro (busca de cerca).
    pub af_macro: bool,
    /// Pedido de video (enfoque continuo de video).
    pub video: bool,
}

impl Default for Controls {
    fn default() -> Self {
        Controls {
            af: Af::Continuous,
            point: None,
            ae_lock: false,
            awb_lock: false,
            ev: 0,
            manual: None,
            awb: val::AWB_MODE_AUTO,
            flash: Flash::Off,
            zoom: 1.0,
            fps: None,
            vstab: val::VSTAB_OFF,
            ois: true,
            high_quality: false,
            minimal_nr: false,
            jpeg_orientation: 0,
            jpeg_quality: 95,
            af_trigger: val::AF_TRIGGER_IDLE,
            ae_trigger: val::AE_PRECAPTURE_IDLE,
            preview_aspect: 4.0 / 3.0,
            wb_manual: None,
            profile: Profile::Normal,
            raw: false,
            af_macro: false,
            video: false,
        }
    }
}

pub struct CameraCtl {
    mgr: *mut ffi::ACameraManager,
    pub cams: Vec<CamInfo>,
    cur: Option<usize>,
    device: *mut ffi::ACameraDevice,
    dev_cb: Box<ffi::ACameraDevice_StateCallbacks>,
    cap_cb: Box<ffi::ACameraCaptureSession_captureCallbacks>,
    bundle: Option<Bundle>,
    graveyard: Vec<Bundle>,
    pub shared: Arc<Shared>,
    seen_frames: u64,
    generation: u64,
    /// IDs que el sistema reporta y los que existen pero no sirven para fotos (diagnóstico).
    pub listed: Vec<String>,
    pub skipped: Vec<String>,
}

/// Búfer de vista previa listo para dibujar.
#[derive(Clone, Copy)]
pub struct PreviewBuf {
    pub hwb: *mut ffi::AHardwareBuffer,
    pub w: i32,
    pub h: i32,
    pub generation: u64,
    /// Inicio de la exposición (ns, reloj de la cámara).
    pub ts: i64,
}

impl CameraCtl {
    pub fn new(shared: Arc<Shared>) -> Result<CameraCtl, String> {
        let mgr = unsafe { ffi::ACameraManager_create() };
        if mgr.is_null() {
            return Err("No hay servicio de cámara".into());
        }
        let ctx = Arc::as_ptr(&shared) as *mut c_void;
        let dev_cb = Box::new(ffi::ACameraDevice_StateCallbacks {
            context: ctx,
            onDisconnected: Some(on_disconnected),
            onError: Some(on_device_error),
        });
        let cap_cb = Box::new(ffi::ACameraCaptureSession_captureCallbacks {
            context: ctx,
            onCaptureStarted: None,
            onCaptureProgressed: None,
            onCaptureCompleted: Some(on_capture_completed),
            onCaptureFailed: Some(on_capture_failed),
            onCaptureSequenceCompleted: None,
            onCaptureSequenceAborted: None,
            onCaptureBufferLost: None,
        });
        let mut ctl = CameraCtl {
            mgr,
            cams: Vec::new(),
            cur: None,
            device: null_mut(),
            dev_cb,
            cap_cb,
            bundle: None,
            graveyard: Vec::new(),
            shared,
            seen_frames: 0,
            generation: 0,
            listed: Vec::new(),
            skipped: Vec::new(),
        };
        ctl.enumerate();
        Ok(ctl)
    }

    fn enumerate(&mut self) {
        let mut list: *mut ffi::ACameraIdList = null_mut();
        let mut ids: Vec<CString> = Vec::new();
        if unsafe { ffi::ACameraManager_getCameraIdList(self.mgr, &mut list) }
            == ffi::camera_status_t::ACAMERA_OK
            && !list.is_null()
        {
            ids = unsafe {
                let l = &*list;
                (0..l.numCameras.max(0) as usize)
                    .map(|i| std::ffi::CStr::from_ptr(*l.cameraIds.add(i)).to_owned())
                    .collect()
            };
            unsafe { ffi::ACameraManager_deleteCameraIdList(list) };
        }
        self.listed = ids.iter().map(|i| i.to_string_lossy().into_owned()).collect();
        // Algunas marcas (Xiaomi) esconden el gran angular y el macro de la lista para otras
        // apps, pero a veces sí dejan leerlos y abrirlos por número: se prueban del 0 al 31.
        let mut candidates: Vec<(CString, bool)> = ids.into_iter().map(|i| (i, false)).collect();
        for n in 0..32 {
            let id = CString::new(n.to_string()).expect("id");
            if !candidates.iter().any(|(c, _)| *c == id) {
                candidates.push((id, true));
            }
        }
        for (id, hidden) in candidates {
            let mut chars: *mut ffi::ACameraMetadata = null_mut();
            if unsafe { ffi::ACameraManager_getCameraCharacteristics(self.mgr, id.as_ptr(), &mut chars) }
                != ffi::camera_status_t::ACAMERA_OK
                || chars.is_null()
            {
                continue;
            }
            let mut info = CamInfo::read(id, &Meta(chars));
            unsafe { ffi::ACameraMetadata_free(chars) };
            info.hidden = hidden;
            // Solo cámaras que sirven para fotos normales y que entregan vista previa.
            if info.caps.contains(&0) && !info.sizes(FMT_PRIVATE).is_empty() {
                log::info!(
                    "Cámara {:?}{}: lado {} giro {} nivel {} manual {} RAW {} zoom {:?} enfoque mín {} focal {:.2} mm",
                    info.id,
                    if hidden { " (oculta)" } else { "" },
                    info.facing,
                    info.orientation,
                    info.hw_level,
                    info.manual_sensor(),
                    info.raw_size().is_some(),
                    info.zoom,
                    info.min_focus,
                    info.focal
                );
                self.cams.push(info);
            } else {
                self.skipped.push(info.id.to_string_lossy().into_owned());
            }
        }
    }

    /// Índice de la cámara principal trasera o delantera.
    pub fn default_index(&self, front: bool) -> Option<usize> {
        let want = if front { val::LENS_FACING_FRONT } else { val::LENS_FACING_BACK };
        self.cams.iter().position(|c| c.facing == want).or(if self.cams.is_empty() { None } else { Some(0) })
    }

    /// Otras cámaras del mismo lado que la principal: (índice, factor de zoom equivalente, tipo).
    /// Incluye el macro aunque su ángulo se parezca al de la principal.
    pub fn lens_options(&self, main: usize) -> Vec<(usize, f32, &'static str)> {
        let Some(m) = self.cams.get(main) else { return Vec::new() };
        let main_fov = m.fov();
        let tm = (main_fov / 2.0).tan();
        let mut v: Vec<(usize, f32, &'static str)> = self
            .cams
            .iter()
            .enumerate()
            .filter(|(i, c)| *i != main && c.facing == m.facing)
            .map(|(i, c)| (i, tm / (c.fov() / 2.0).tan(), c.lens_kind(main_fov)))
            .filter(|(_, f, kind)| *kind == "Macro" || ((0.3..5.0).contains(f) && (f - 1.0).abs() > 0.15))
            .collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        // Una sola opción por tipo y factor parecido (evita repetidas de la misma lente).
        v.dedup_by(|a, b| a.2 == b.2 && (a.1 - b.1).abs() < 0.1);
        v
    }

    pub fn current(&self) -> Option<usize> {
        self.cur
    }

    pub fn info(&self) -> Option<&CamInfo> {
        self.cur.and_then(|i| self.cams.get(i))
    }

    pub fn is_open(&self) -> bool {
        !self.device.is_null()
    }

    pub fn has_session(&self) -> bool {
        self.bundle.is_some()
    }

    pub fn open(&mut self, idx: usize) -> Result<(), String> {
        if self.cur == Some(idx) && !self.device.is_null() {
            return Ok(());
        }
        self.close();
        let info = self.cams.get(idx).ok_or("No existe esa cámara")?;
        if let Ok(mut e) = self.shared.device_error.lock() {
            *e = None;
        }
        let mut dev: *mut ffi::ACameraDevice = null_mut();
        let st = unsafe {
            ffi::ACameraManager_openCamera(self.mgr, info.id.as_ptr(), &mut *self.dev_cb, &mut dev)
        };
        if st != ffi::camera_status_t::ACAMERA_OK || dev.is_null() {
            return Err(match st.0 {
                -10013 => "La cámara está ocupada por otra app.".to_string(),
                -10012 => "La cámara está desactivada por el sistema.".to_string(),
                -10004 => "No hay permiso para usar la cámara.".to_string(),
                c => format!("No se pudo abrir la cámara ({c})."),
            });
        }
        self.device = dev;
        self.cur = Some(idx);
        Ok(())
    }

    pub fn close(&mut self) {
        if let Some(b) = &mut self.bundle {
            unsafe { b.close_session() };
        }
        if !self.device.is_null() {
            // Cerrar el dispositivo es síncrono: al volver, todas las sesiones están cerradas.
            unsafe { ffi::ACameraDevice_close(self.device) };
            self.device = null_mut();
        }
        if let Some(mut b) = self.bundle.take() {
            unsafe { b.free() };
        }
        for mut b in self.graveyard.drain(..) {
            unsafe { b.free() };
        }
        self.cur = None;
        self.generation += 1;
    }

    /// Arma una sesión nueva. La anterior se cierra sola y sus lectores se liberan después.
    pub fn configure(&mut self, cfg: &PipelineCfg, sinks: &Sinks) -> Result<Option<Arc<YuvReader>>, String> {
        if self.device.is_null() {
            return Err("La cámara no está abierta".into());
        }
        // La sesión anterior deja de mandar cuadros; se reemplaza más abajo.
        if let Some(old) = self.bundle.as_mut() {
            unsafe {
                if !old.session.is_null() {
                    ffi::ACameraCaptureSession_stopRepeating(old.session);
                }
                for img in old.held.drain(..) {
                    ffi::AImage_delete(img);
                }
            }
        }
        self.generation += 1;
        let mut outputs = Vec::new();
        // 6 búferes: 2 en uso por la GPU y holgura para no perder cuadros al estabilizar el video.
        let mut preview = Output::reader(cfg.preview.0, cfg.preview.1, FMT_PRIVATE, Some(GPU_SAMPLED), 6)?;
        let listener = ffi::AImageReader_ImageListener {
            context: Arc::as_ptr(&self.shared) as *mut c_void,
            onImageAvailable: Some(on_preview_image),
        };
        let mut l = listener;
        unsafe { ffi::AImageReader_setImageListener(preview.reader, &mut l) };
        preview.yuv_handle = None;
        outputs.push(preview);
        let preview_idx = 0;

        let mut yuv_handle = None;
        let still_idx = match cfg.still {
            Still::None => None,
            Still::Jpeg(w, h) => {
                let mut o = Output::reader(w, h, FMT_JPEG, None, 4)?;
                {
                    let ctx = Box::new(JpegCtx(sinks.jpeg.clone()));
                    let mut l = ffi::AImageReader_ImageListener {
                        context: &*ctx as *const JpegCtx as *mut c_void,
                        onImageAvailable: Some(on_jpeg_image),
                    };
                    unsafe { ffi::AImageReader_setImageListener(o.reader, &mut l) };
                    o._jpeg = Some(ctx);
                }
                outputs.push(o);
                Some(outputs.len() - 1)
            }
            Still::Yuv(w, h) => {
                let mut o = Output::reader(w, h, FMT_YUV, None, 3)?;
                let handle = Arc::new(YuvReader { ptr: Mutex::new(o.reader as usize) });
                {
                    let ctx = Box::new(YuvCtx(sinks.yuv.clone()));
                    let mut l = ffi::AImageReader_ImageListener {
                        context: &*ctx as *const YuvCtx as *mut c_void,
                        onImageAvailable: Some(on_yuv_image),
                    };
                    unsafe { ffi::AImageReader_setImageListener(o.reader, &mut l) };
                    o._yuv = Some(ctx);
                }
                o.yuv_handle = Some(handle.clone());
                yuv_handle = Some(handle);
                outputs.push(o);
                Some(outputs.len() - 1)
            }
        };
        let encoder_idx = match cfg.encoder {
            Some(win) if !win.is_null() => {
                outputs.push(Output::window(win)?);
                Some(outputs.len() - 1)
            }
            _ => None,
        };
        let raw_idx = match cfg.raw {
            Some((w, h)) => {
                let mut o = Output::reader(w, h, FMT_RAW16, None, 2)?;
                let ctx = Box::new(RawCtx(sinks.raw.clone()));
                let mut l = ffi::AImageReader_ImageListener {
                    context: &*ctx as *const RawCtx as *mut c_void,
                    onImageAvailable: Some(on_raw_image),
                };
                unsafe { ffi::AImageReader_setImageListener(o.reader, &mut l) };
                o._raw = Some(ctx);
                outputs.push(o);
                Some(outputs.len() - 1)
            }
            None => None,
        };

        let mut container: *mut ffi::ACaptureSessionOutputContainer = null_mut();
        unsafe {
            if ffi::ACaptureSessionOutputContainer_create(&mut container) != ffi::camera_status_t::ACAMERA_OK
            {
                for o in outputs.iter_mut() {
                    o.free();
                }
                return Err("No se pudo crear la sesión".into());
            }
            for o in &outputs {
                ffi::ACaptureSessionOutputContainer_add(container, o.sess_out);
            }
        }
        let flags = Arc::new(SessionFlags { closed: AtomicBool::new(false) });
        let state_cb = Box::new(ffi::ACameraCaptureSession_stateCallbacks {
            context: Arc::as_ptr(&flags) as *mut c_void,
            onClosed: Some(on_session_closed),
            onReady: Some(on_session_noop),
            onActive: Some(on_session_noop),
        });
        // Crear la sesión nueva reemplaza a la anterior sin desconfigurar la cámara de por medio.
        let mut session: *mut ffi::ACameraCaptureSession = null_mut();
        let st = unsafe {
            ffi::ACameraDevice_createCaptureSession(self.device, container, &*state_cb, &mut session)
        };
        // La anterior ya no sirve: soltar nuestra referencia. Sus lectores se liberan cuando el
        // sistema confirme el cierre (callback onClosed).
        if let Some(mut old) = self.bundle.take() {
            unsafe { old.close_session() };
            self.graveyard.push(old);
        }

        let mut bundle = Bundle {
            session,
            container,
            outputs,
            preview_idx,
            still_idx,
            encoder_idx,
            raw_idx,
            flags,
            _state_cb: state_cb,
            held: VecDeque::new(),
        };
        if st != ffi::camera_status_t::ACAMERA_OK || session.is_null() {
            unsafe { bundle.free() };
            return Err(format!("La cámara no aceptó esta combinación ({}).", st.0));
        }
        self.bundle = Some(bundle);
        self.seen_frames = self.shared.preview_frames.load(Ordering::Acquire);
        Ok(yuv_handle)
    }

    /// Libera las sesiones viejas que ya cerraron.
    pub fn reap(&mut self) {
        let mut i = 0;
        while i < self.graveyard.len() {
            let b = &self.graveyard[i];
            if b.flags.closed.load(Ordering::Acquire) {
                let mut b = self.graveyard.swap_remove(i);
                unsafe { b.free() };
            } else {
                i += 1;
            }
        }
    }

    /// Convierte un punto de la vista previa (0..1) en una región de medición.
    fn region(&self, info: &CamInfo, p: (f32, f32), zoom: f32, stream_aspect: f32) -> [i32; 5] {
        let (aw, ah) = (info.active.2 as f32, info.active.3 as f32);
        let fov_aspect = aw / ah.max(1.0);
        let (mut fx, mut fy) = p;
        if stream_aspect > fov_aspect {
            fy = 0.5 + (fy - 0.5) * (fov_aspect / stream_aspect);
        } else {
            fx = 0.5 + (fx - 0.5) * (stream_aspect / fov_aspect);
        }
        let (ox, oy, cw, ch) = if info.zoom_ratio_api {
            (0.0, 0.0, aw, ah)
        } else {
            let z = zoom.max(1.0);
            (aw * (1.0 - 1.0 / z) / 2.0, ah * (1.0 - 1.0 / z) / 2.0, aw / z, ah / z)
        };
        let cx = ox + fx.clamp(0.0, 1.0) * cw;
        let cy = oy + fy.clamp(0.0, 1.0) * ch;
        let half = 0.07 * cw.min(ch);
        let x0 = (cx - half).clamp(0.0, aw - 2.0) as i32;
        let y0 = (cy - half).clamp(0.0, ah - 2.0) as i32;
        let x1 = (cx + half).clamp(x0 as f32 + 1.0, aw - 1.0) as i32;
        let y1 = (cy + half).clamp(y0 as f32 + 1.0, ah - 1.0) as i32;
        [x0, y0, x1, y1, 1000]
    }

    fn build_request(&self, c: &Controls, purpose: Purpose) -> Result<*mut ffi::ACaptureRequest, String> {
        let b = self.bundle.as_ref().ok_or("Sin sesión")?;
        let info = self.info().ok_or("Sin cámara")?;
        let template = match purpose {
            Purpose::Preview => ffi::ACameraDevice_request_template::TEMPLATE_PREVIEW,
            Purpose::Record => ffi::ACameraDevice_request_template::TEMPLATE_RECORD,
            Purpose::Still => ffi::ACameraDevice_request_template::TEMPLATE_STILL_CAPTURE,
        };
        let mut req: *mut ffi::ACaptureRequest = null_mut();
        if unsafe { ffi::ACameraDevice_createCaptureRequest(self.device, template, &mut req) }
            != ffi::camera_status_t::ACAMERA_OK
            || req.is_null()
        {
            return Err("No se pudo crear el pedido".into());
        }
        unsafe {
            ffi::ACaptureRequest_addTarget(req, b.outputs[b.preview_idx].target);
            match purpose {
                Purpose::Record => {
                    if let Some(i) = b.encoder_idx {
                        ffi::ACaptureRequest_addTarget(req, b.outputs[i].target);
                    }
                }
                Purpose::Still => {
                    if let Some(i) = b.still_idx {
                        ffi::ACaptureRequest_addTarget(req, b.outputs[i].target);
                    }
                    if let (true, Some(i)) = (c.raw, b.raw_idx) {
                        ffi::ACaptureRequest_addTarget(req, b.outputs[i].target);
                    }
                }
                Purpose::Preview => {}
            }
        }
        self.apply(req, info, c, purpose);
        Ok(req)
    }

    fn apply(&self, req: *mut ffi::ACaptureRequest, info: &CamInfo, c: &Controls, purpose: Purpose) {
        let set_u8 = |t: u32, v: u8| unsafe { ffi::ACaptureRequest_setEntry_u8(req, t, 1, &v) };
        let set_i32s = |t: u32, v: &[i32]| unsafe {
            ffi::ACaptureRequest_setEntry_i32(req, t, v.len() as u32, v.as_ptr())
        };
        let set_i64 = |t: u32, v: i64| unsafe { ffi::ACaptureRequest_setEntry_i64(req, t, 1, &v) };
        let set_f32 = |t: u32, v: f32| unsafe { ffi::ACaptureRequest_setEntry_float(req, t, 1, &v) };

        set_u8(tag!(ACAMERA_CONTROL_MODE), val::CONTROL_MODE_AUTO);
        set_u8(
            tag!(ACAMERA_CONTROL_CAPTURE_INTENT),
            match purpose {
                Purpose::Preview => val::INTENT_PREVIEW,
                Purpose::Record => val::INTENT_RECORD,
                Purpose::Still => val::INTENT_STILL,
            },
        );

        // Enfoque
        let region = c.point.map(|p| self.region(info, p, c.zoom, c.preview_aspect));
        if info.has_autofocus() {
            match c.af {
                Af::Manual(d) if info.can_manual_focus() => {
                    set_u8(tag!(ACAMERA_CONTROL_AF_MODE), val::AF_MODE_OFF);
                    set_f32(tag!(ACAMERA_LENS_FOCUS_DISTANCE), d.clamp(0.0, info.min_focus));
                }
                Af::Single => {
                    // De cerca conviene el modo macro: busca primero en distancias cortas.
                    let mode = if c.af_macro && info.af_modes.contains(&val::AF_MODE_MACRO) {
                        val::AF_MODE_MACRO
                    } else {
                        val::AF_MODE_AUTO
                    };
                    set_u8(tag!(ACAMERA_CONTROL_AF_MODE), mode);
                }
                _ => {
                    // De cerca (insectos, macro), el continuo de fotos reacciona más rápido que el de
                    // video, que es lento a propósito para que no "brinque".
                    let want = if (purpose == Purpose::Record || c.video) && !c.af_macro {
                        val::AF_MODE_CONTINUOUS_VIDEO
                    } else {
                        val::AF_MODE_CONTINUOUS_PICTURE
                    };
                    let mode = if info.af_modes.contains(&want) {
                        want
                    } else if info.af_modes.contains(&val::AF_MODE_CONTINUOUS_PICTURE) {
                        val::AF_MODE_CONTINUOUS_PICTURE
                    } else {
                        val::AF_MODE_AUTO
                    };
                    set_u8(tag!(ACAMERA_CONTROL_AF_MODE), mode);
                }
            }
            if let Some(r) = region
                && info.max_regions.2 > 0
                && !matches!(c.af, Af::Manual(_))
            {
                set_i32s(tag!(ACAMERA_CONTROL_AF_REGIONS), &r);
            }
            set_u8(tag!(ACAMERA_CONTROL_AF_TRIGGER), c.af_trigger);
        }

        // Exposición
        let manual = c.manual.filter(|_| info.manual_sensor() && info.ae_modes.contains(&val::AE_MODE_OFF));
        if let Some((t, iso)) = manual {
            let t = t.clamp(info.exposure.0, info.exposure.1);
            set_u8(tag!(ACAMERA_CONTROL_AE_MODE), val::AE_MODE_OFF);
            set_i64(tag!(ACAMERA_SENSOR_EXPOSURE_TIME), t);
            set_i32s(tag!(ACAMERA_SENSOR_SENSITIVITY), &[iso.clamp(info.iso.0, info.iso.1)]);
            let frame = if purpose == Purpose::Record {
                c.fps.map(|f| 1_000_000_000 / f.1.max(1) as i64).unwrap_or(33_333_333).max(t)
            } else {
                t.max(33_333_333)
            };
            set_i64(tag!(ACAMERA_SENSOR_FRAME_DURATION), frame.min(info.max_frame_ns.max(t)));
            set_u8(
                tag!(ACAMERA_FLASH_MODE),
                if c.flash == Flash::Torch && info.flash {
                    val::FLASH_MODE_TORCH
                } else {
                    val::FLASH_MODE_OFF
                },
            );
        } else {
            let ae_mode = match c.flash {
                Flash::Auto if info.flash && info.ae_modes.contains(&val::AE_MODE_ON_AUTO_FLASH) => {
                    val::AE_MODE_ON_AUTO_FLASH
                }
                Flash::On if info.flash && info.ae_modes.contains(&val::AE_MODE_ON_ALWAYS_FLASH) => {
                    val::AE_MODE_ON_ALWAYS_FLASH
                }
                _ => val::AE_MODE_ON,
            };
            set_u8(tag!(ACAMERA_CONTROL_AE_MODE), ae_mode);
            set_u8(
                tag!(ACAMERA_FLASH_MODE),
                if c.flash == Flash::Torch && info.flash {
                    val::FLASH_MODE_TORCH
                } else {
                    val::FLASH_MODE_OFF
                },
            );
            set_i32s(
                tag!(ACAMERA_CONTROL_AE_EXPOSURE_COMPENSATION),
                &[c.ev.clamp(info.ae_comp.0, info.ae_comp.1)],
            );
            set_u8(tag!(ACAMERA_CONTROL_AE_LOCK), c.ae_lock as u8);
            if let Some(r) = region
                && info.max_regions.0 > 0
            {
                set_i32s(tag!(ACAMERA_CONTROL_AE_REGIONS), &r);
            }
            if let Some((lo, hi)) = c.fps {
                set_i32s(tag!(ACAMERA_CONTROL_AE_TARGET_FPS_RANGE), &[lo, hi]);
            }
            set_u8(tag!(ACAMERA_CONTROL_AE_PRECAPTURE_TRIGGER), c.ae_trigger);
        }

        // Balance de blancos: propio (Kelvin, bajo el agua) o un modo de la cámara.
        match &c.wb_manual {
            Some((gains, transform)) if info.manual_color() => {
                set_u8(tag!(ACAMERA_CONTROL_AWB_MODE), 0);
                set_u8(tag!(ACAMERA_COLOR_CORRECTION_MODE), 0); // TRANSFORM_MATRIX
                unsafe {
                    ffi::ACaptureRequest_setEntry_float(
                        req,
                        tag!(ACAMERA_COLOR_CORRECTION_GAINS),
                        4,
                        gains.as_ptr(),
                    );
                    let t: Vec<ffi::ACameraMetadata_rational> = transform
                        .iter()
                        .map(|(n, d)| ffi::ACameraMetadata_rational { numerator: *n, denominator: *d })
                        .collect();
                    ffi::ACaptureRequest_setEntry_rational(
                        req,
                        tag!(ACAMERA_COLOR_CORRECTION_TRANSFORM),
                        9,
                        t.as_ptr(),
                    );
                }
            }
            _ => {
                let awb = if info.awb_modes.contains(&c.awb) { c.awb } else { val::AWB_MODE_AUTO };
                set_u8(tag!(ACAMERA_CONTROL_AWB_MODE), awb);
                set_u8(tag!(ACAMERA_CONTROL_AWB_LOCK), c.awb_lock as u8);
            }
        }

        // Perfil de color (curva de tono propia).
        if c.profile != Profile::Normal && info.tonemap_curve && info.tonemap_points >= 16 {
            let n = (info.tonemap_points as usize).min(64);
            let curve = crate::color::tone_curve(c.profile, n);
            set_u8(tag!(ACAMERA_TONEMAP_MODE), 0); // CONTRAST_CURVE
            for t in [
                tag!(ACAMERA_TONEMAP_CURVE_RED),
                tag!(ACAMERA_TONEMAP_CURVE_GREEN),
                tag!(ACAMERA_TONEMAP_CURVE_BLUE),
            ] {
                unsafe { ffi::ACaptureRequest_setEntry_float(req, t, curve.len() as u32, curve.as_ptr()) };
            }
        }

        // Zoom
        let z = c.zoom.clamp(info.zoom.0, info.zoom.1);
        if info.zoom_ratio_api {
            set_f32(tag!(ACAMERA_CONTROL_ZOOM_RATIO), z);
        } else if z > 1.0 {
            let (aw, ah) = (info.active.2 as f32, info.active.3 as f32);
            let (cw, ch) = (aw / z, ah / z);
            set_i32s(
                tag!(ACAMERA_SCALER_CROP_REGION),
                &[((aw - cw) / 2.0) as i32, ((ah - ch) / 2.0) as i32, cw as i32, ch as i32],
            );
        }

        // Estabilización
        if !info.vstab_modes.is_empty() {
            let mode = if info.vstab_modes.contains(&c.vstab) {
                c.vstab
            } else if c.vstab == val::VSTAB_PREVIEW && info.vstab_modes.contains(&val::VSTAB_ON) {
                val::VSTAB_ON
            } else {
                val::VSTAB_OFF
            };
            set_u8(tag!(ACAMERA_CONTROL_VIDEO_STABILIZATION_MODE), mode);
        }
        if info.ois_modes.contains(&val::OIS_ON) {
            let ois =
                if c.ois || !info.ois_modes.contains(&val::OIS_OFF) { val::OIS_ON } else { val::OIS_OFF };
            set_u8(tag!(ACAMERA_LENS_OPTICAL_STABILIZATION_MODE), ois);
        }

        // Ruido y nitidez
        let nr = if c.minimal_nr && info.nr_modes.contains(&val::NR_MINIMAL) {
            Some(val::NR_MINIMAL)
        } else if c.high_quality && info.nr_modes.contains(&val::NR_HIGH_QUALITY) {
            Some(val::NR_HIGH_QUALITY)
        } else if info.nr_modes.contains(&val::NR_FAST) {
            Some(val::NR_FAST)
        } else {
            None
        };
        if let Some(nr) = nr {
            set_u8(tag!(ACAMERA_NOISE_REDUCTION_MODE), nr);
        }
        let edge = if c.high_quality && info.edge_modes.contains(&val::EDGE_HIGH_QUALITY) {
            Some(val::EDGE_HIGH_QUALITY)
        } else if info.edge_modes.contains(&val::EDGE_FAST) {
            Some(val::EDGE_FAST)
        } else {
            None
        };
        if let Some(e) = edge {
            set_u8(tag!(ACAMERA_EDGE_MODE), e);
        }

        if purpose == Purpose::Still {
            set_i32s(tag!(ACAMERA_JPEG_ORIENTATION), &[c.jpeg_orientation.rem_euclid(360)]);
            set_u8(tag!(ACAMERA_JPEG_QUALITY), c.jpeg_quality.clamp(50, 100));
        }
    }

    /// Cambia el pedido continuo (vista previa o grabación).
    pub fn set_repeating(&mut self, c: &Controls, purpose: Purpose) -> Result<(), String> {
        let session = self.bundle.as_ref().map(|b| b.session).ok_or("Sin sesión")?;
        let mut req = self.build_request(c, purpose)?;
        let st = unsafe {
            ffi::ACameraCaptureSession_setRepeatingRequest(
                session,
                &mut *self.cap_cb,
                1,
                &mut req,
                null_mut(),
            )
        };
        unsafe { ffi::ACaptureRequest_free(req) };
        if st != ffi::camera_status_t::ACAMERA_OK {
            return Err(format!("La cámara rechazó la vista previa ({}).", st.0));
        }
        Ok(())
    }

    /// Manda uno o varios pedidos sueltos (foto, ráfaga o disparo de enfoque).
    pub fn capture(&mut self, reqs: &[(Controls, Purpose)]) -> Result<(), String> {
        let session = self.bundle.as_ref().map(|b| b.session).ok_or("Sin sesión")?;
        let mut built = Vec::with_capacity(reqs.len());
        for (c, p) in reqs {
            match self.build_request(c, *p) {
                Ok(r) => built.push(r),
                Err(e) => {
                    for r in built {
                        unsafe { ffi::ACaptureRequest_free(r) };
                    }
                    return Err(e);
                }
            }
        }
        let st = unsafe {
            ffi::ACameraCaptureSession_capture(
                session,
                &mut *self.cap_cb,
                built.len() as c_int,
                built.as_mut_ptr(),
                null_mut(),
            )
        };
        for r in built {
            unsafe { ffi::ACaptureRequest_free(r) };
        }
        if st != ffi::camera_status_t::ACAMERA_OK {
            return Err(format!("La cámara no pudo tomar la foto ({}).", st.0));
        }
        Ok(())
    }

    pub fn has_still_output(&self) -> bool {
        self.bundle.as_ref().map(|b| b.still_idx.is_some()).unwrap_or(false)
    }

    /// Cuadros nuevos de la vista previa. Con `all`, todos los que esperan y en orden (para el
    /// estabilizador, que no debe saltarse ninguno al grabar); si no, solo el más reciente. Los
    /// búferes de cuadros anteriores se sueltan al empezar (ya los usó la GPU), dejando 2.
    pub fn poll_frames(&mut self, all: bool) -> Vec<PreviewBuf> {
        let mut out = Vec::new();
        let frames = self.shared.preview_frames.load(Ordering::Acquire);
        let generation = self.generation;
        let Some(b) = self.bundle.as_mut() else { return out };
        while b.held.len() > 2 {
            if let Some(old) = b.held.pop_front() {
                unsafe { ffi::AImage_delete(old) };
            }
        }
        if frames == self.seen_frames && !b.held.is_empty() {
            return out;
        }
        self.seen_frames = frames;
        let reader = b.outputs[b.preview_idx].reader;
        loop {
            let mut img: *mut ffi::AImage = null_mut();
            let st = unsafe {
                if all {
                    ffi::AImageReader_acquireNextImage(reader, &mut img)
                } else {
                    ffi::AImageReader_acquireLatestImage(reader, &mut img)
                }
            };
            if st != ffi::media_status_t::AMEDIA_OK || img.is_null() {
                break;
            }
            b.held.push_back(img);
            if !all {
                while b.held.len() > 2 {
                    if let Some(old) = b.held.pop_front() {
                        unsafe { ffi::AImage_delete(old) };
                    }
                }
            }
            let mut hwb: *mut ffi::AHardwareBuffer = null_mut();
            let (mut w, mut h, mut ts) = (0, 0, 0i64);
            unsafe {
                ffi::AImage_getHardwareBuffer(img, &mut hwb);
                ffi::AImage_getWidth(img, &mut w);
                ffi::AImage_getHeight(img, &mut h);
                ffi::AImage_getTimestamp(img, &mut ts);
            }
            if !hwb.is_null() {
                out.push(PreviewBuf { hwb, w, h, generation, ts });
            }
            // Sin `all` basta uno; con `all`, sin pasar del máximo de búferes del lector.
            if !all || b.held.len() >= 6 {
                break;
            }
        }
        out
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn live(&self) -> Live {
        self.shared.live.lock().map(|l| *l).unwrap_or_default()
    }

    /// Error del dispositivo (desconexión, otra app...). Se consume al leerlo.
    pub fn take_error(&self) -> Option<String> {
        self.shared.device_error.lock().ok().and_then(|mut e| e.take())
    }
}

impl Drop for CameraCtl {
    fn drop(&mut self) {
        self.close();
        if !self.mgr.is_null() {
            unsafe { ffi::ACameraManager_delete(self.mgr) };
        }
    }
}

/// Transformación de coordenadas de pantalla (u, v en 0..1, arriba-izquierda) a coordenadas del
/// búfer de la cámara (s, t). Considera el giro del sensor y el espejo de la cámara frontal.
pub fn stream_transform(orientation: i32, front: bool) -> ([f32; 3], [f32; 3]) {
    let (mut ms, mut mt) = match orientation.rem_euclid(360) {
        90 => ([0.0, 1.0, 0.0], [-1.0, 0.0, 1.0]),
        180 => ([-1.0, 0.0, 1.0], [0.0, -1.0, 1.0]),
        270 => ([0.0, -1.0, 1.0], [1.0, 0.0, 0.0]),
        _ => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    };
    if front {
        // u -> 1 - u antes de girar (espejo como en un selfie).
        ms = [-ms[0], ms[1], ms[2] + ms[0]];
        mt = [-mt[0], mt[1], mt[2] + mt[0]];
    }
    (ms, mt)
}

/// Giro (en grados) que necesita una foto para verse derecha, como en la documentación de Android.
pub fn jpeg_orientation(sensor: i32, device_deg: i32, front: bool) -> i32 {
    let d = if front { -device_deg } else { device_deg };
    (sensor + d + 360).rem_euclid(360)
}

/// Convierte un punto tocado en pantalla (u, v) al sistema de la vista previa del sensor (s, t).
pub fn screen_to_stream(u: f32, v: f32, orientation: i32, front: bool) -> (f32, f32) {
    let (ms, mt) = stream_transform(orientation, front);
    (ms[0] * u + ms[1] * v + ms[2], mt[0] * u + mt[1] * v + mt[2])
}
