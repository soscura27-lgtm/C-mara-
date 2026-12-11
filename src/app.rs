//! Estado de la app y ciclo principal: vida de la actividad, cámara, disparo, grabación,
//! análisis de escena y dibujo.

use crate::android;
use crate::bus::{AppEvent, Bus};
use crate::camera::{
    self, Af, CamInfo, CameraCtl, Controls, JpegSink, PipelineCfg, PreviewBuf, Purpose, Shared, Still,
    YuvReader, YuvSink, val,
};
use crate::exif::ExifInfo;
use crate::gfx::{Gfx, PreviewStyle};
use crate::imaging::Recipe;
use crate::input::TouchInput;
use crate::recorder::{RecordCfg, Recorder};
use crate::sensors::Sensors;
use crate::settings::{Capture, Flash, PhotoRes, Scene, Settings, VideoKind};
use crate::stacker::{StackJob, StackWorker};
use crate::storage::{JpegReceiver, Saver, Stamp};
use crate::update::{UpdState, Updater};
use android_activity::input::{InputEvent, KeyAction, KeyEvent, Keycode};
use android_activity::ndk::native_window::NativeWindow;
use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent, WindowManagerFlags};
use jni::objects::GlobalRef;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Perm {
    Unknown,
    Asking,
    Granted,
    Denied { permanent: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Camera,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shot {
    Idle,
    Countdown { until: Instant, total: u8 },
    Precapture { since: Instant, count: usize, af_locked: bool },
    Capturing { since: Instant, remaining: usize },
    Stacking { since: Instant, done: usize, total: usize },
}

#[derive(Clone, Copy, Debug)]
pub struct Focus {
    /// Punto tocado, relativo a la vista previa en pantalla (0..1).
    pub uv: (f32, f32),
    /// El mismo punto en coordenadas del sensor.
    pub stream: (f32, f32),
    pub at: Instant,
    pub locked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProParam {
    Iso,
    Shutter,
    Focus,
    Awb,
    Ev,
}

#[derive(Clone, Copy, Debug)]
pub struct Pro {
    pub manual: Option<(i64, i32)>,
    pub focus: Option<f32>,
    pub awb: u8,
    pub param: ProParam,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Analysis {
    pub valid: bool,
    pub hist: [f32; 32],
    pub mean: f32,
    pub p_bright: f32,
    pub max: f32,
    pub dark_frac: f32,
    pub warm: f32,
    pub top_vs_bottom: f32,
    pub bright_uv: Option<(f32, f32)>,
    pub bright_frac: f32,
}

pub enum Action {
    Shutter,
    SetScene(Scene),
    SetCapture(Capture),
    SwitchCamera,
    CycleFlash,
    CycleTimer,
    ToggleGrid,
    CycleVideoRes,
    CycleVideoKind,
    ToggleAudio,
    TogglePause,
    FocusAt(f32, f32),
    LockAt(f32, f32),
    SetEv(i32),
    ZoomMul(f32),
    Lens(Option<usize>, f32),
    OpenGallery,
    OpenSettings,
    CloseSettings,
    SettingsChanged,
    CheckUpdate,
    DownloadUpdate,
    OpenUrl(String),
    RequestPermission,
    AcceptSuggestion(Scene),
    DismissSuggestion(Scene),
    ProManual(Option<(i64, i32)>),
    ProFocus(Option<f32>),
    ProAwb(u8),
    ProParam(ProParam),
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct PipeKey {
    cam: usize,
    preview: (i32, i32),
    still: Still,
    encoder: bool,
}

/// Distribución de la pantalla (en puntos de egui).
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub screen: egui::Rect,
    pub safe: egui::Rect,
    pub top_bar: egui::Rect,
    pub preview: egui::Rect,
    pub scenes: egui::Rect,
    pub modes: egui::Rect,
    pub shutter: egui::Pos2,
    /// Línea más baja de la vista previa que no tapan las escenas (para botones encima del video).
    pub overlay_bottom: f32,
}

pub struct App {
    pub app: AndroidApp,
    pub bus: Bus,
    rx: Receiver<AppEvent>,
    pub settings: Settings,
    settings_path: Option<PathBuf>,
    window: Option<NativeWindow>,
    gfx: Option<Gfx>,
    pub egui: egui::Context,
    touch: TouchInput,
    pub ppp: f32,
    pub cam: Option<CameraCtl>,
    shared: Arc<Shared>,
    pub sensors: Sensors,
    _saver: Saver,
    jpeg: Arc<JpegReceiver>,
    pub stackw: StackWorker,
    yuv: Option<Arc<YuvReader>>,
    pub updater: Updater,
    pub rec: Option<Recorder>,
    pub rec_finishing: bool,
    pub resumed: bool,
    pub perm: Perm,
    asked_perm: bool,
    pub cam_status: Option<String>,
    retry_at: Option<Instant>,
    configured: Option<PipeKey>,
    applied: Option<(Controls, Purpose)>,
    applied_at: Instant,
    pub selected_cam: Option<usize>,
    pub zoom: f32,
    pub focus: Option<Focus>,
    pub ev: i32,
    pub pro: Pro,
    pub moon_exp: i64,
    pub shot: Shot,
    preview: Option<PreviewBuf>,
    pub analysis: Analysis,
    analysis_at: Instant,
    pub thumb: Option<egui::TextureHandle>,
    want_thumb: bool,
    pub last_media: Option<(GlobalRef, &'static str)>,
    pub toasts: Vec<(String, Instant)>,
    pub flash_at: Option<Instant>,
    pub screen: Screen,
    pub hint_at: Option<Instant>,
    pub suggestion: Option<(Scene, Instant)>,
    pub dismissed: Option<(Scene, Instant)>,
    pub actions: Vec<Action>,
    redraw: bool,
    repaint_at: Option<Instant>,
    pub start: Instant,
    pub device_names: (String, String),
    update_announced: bool,
    pub layout: Layout,
}

const LONG_WAIT: Duration = Duration::from_millis(1000);

impl App {
    fn new(app: AndroidApp) -> App {
        let (bus, rx) = Bus::new(app.create_waker());
        let settings_path = app.internal_data_path().map(|p| p.join("ajustes.json"));
        let settings = settings_path.as_deref().map(Settings::load).unwrap_or_default();
        let saver = Saver::spawn(bus.clone());
        let jpeg = Arc::new(JpegReceiver::new(saver.clone(), bus.clone()));
        let stackw = StackWorker::spawn(bus.clone(), saver.clone());
        let shared = Shared::new(app.create_waker());
        let egui = egui::Context::default();
        crate::ui::setup_style(&egui);
        let updater = Updater::new(bus.clone());
        let screen0 = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 800.0));
        App {
            app,
            bus,
            rx,
            settings,
            settings_path,
            window: None,
            gfx: None,
            egui,
            touch: TouchInput::default(),
            ppp: 2.75,
            cam: None,
            shared,
            sensors: Sensors::new(),
            _saver: saver,
            jpeg,
            stackw,
            yuv: None,
            updater,
            rec: None,
            rec_finishing: false,
            resumed: false,
            perm: Perm::Unknown,
            asked_perm: false,
            cam_status: None,
            retry_at: None,
            configured: None,
            applied: None,
            applied_at: Instant::now(),
            selected_cam: None,
            zoom: 1.0,
            focus: None,
            ev: 0,
            pro: Pro { manual: None, focus: None, awb: val::AWB_MODE_AUTO, param: ProParam::Iso },
            moon_exp: 1_000_000,
            shot: Shot::Idle,
            preview: None,
            analysis: Analysis::default(),
            analysis_at: Instant::now(),
            thumb: None,
            want_thumb: false,
            last_media: None,
            toasts: Vec::new(),
            flash_at: None,
            screen: Screen::Camera,
            hint_at: None,
            suggestion: None,
            dismissed: None,
            actions: Vec::new(),
            redraw: true,
            repaint_at: None,
            start: Instant::now(),
            device_names: ("Android".into(), "Android".into()),
            update_announced: false,
            layout: Layout {
                screen: screen0,
                safe: screen0,
                top_bar: screen0,
                preview: screen0,
                scenes: screen0,
                modes: screen0,
                shutter: egui::Pos2::ZERO,
                overlay_bottom: 800.0,
            },
        }
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        log::info!("Aviso: {msg}");
        self.toasts.push((msg, Instant::now()));
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        self.redraw = true;
    }

    pub fn info(&self) -> Option<&CamInfo> {
        self.cam.as_ref().and_then(|c| c.info())
    }

    pub fn live(&self) -> camera::Live {
        self.cam.as_ref().map(|c| c.live()).unwrap_or_default()
    }

    pub fn is_recording(&self) -> bool {
        self.rec.is_some() && !self.rec_finishing
    }

    pub fn preview_missing(&self) -> bool {
        self.perm == Perm::Granted && self.cam_status.is_none() && self.preview.is_none()
    }

    pub fn busy_capturing(&self) -> bool {
        !matches!(self.shot, Shot::Idle) || self.stackw.is_busy()
    }

    fn save_settings(&self) {
        if let Some(p) = &self.settings_path
            && let Err(e) = self.settings.save(p)
        {
            log::warn!("No se guardaron los ajustes: {e}");
        }
    }

    fn update_ppp(&mut self) {
        let dpi = self.app.config().density().unwrap_or(440) as f32;
        self.ppp = (dpi / 160.0).clamp(1.0, 5.0);
    }

    // ------------------------------------------------------------------ Ciclo de vida

    fn on_main_event(&mut self, ev: MainEvent) -> bool {
        self.redraw = true;
        match ev {
            MainEvent::InitWindow { .. } => {
                if let Some(w) = self.app.native_window() {
                    let ptr = w.ptr().as_ptr() as *mut std::ffi::c_void;
                    match self.gfx.as_mut() {
                        Some(g) => {
                            if let Err(e) = g.attach(ptr) {
                                log::error!("{e}");
                            }
                        }
                        None => match Gfx::new(ptr) {
                            Ok(g) => self.gfx = Some(g),
                            Err(e) => log::error!("Gráficos: {e}"),
                        },
                    }
                    self.window = Some(w);
                }
            }
            MainEvent::TerminateWindow { .. } => {
                if let Some(g) = self.gfx.as_mut() {
                    g.detach();
                }
                self.window = None;
            }
            MainEvent::Resume { .. } => {
                self.resumed = true;
                self.update_ppp();
                self.check_permission();
                self.sensors.start(&android::package_name());
                if self.device_names.0 == "Android" {
                    self.device_names = android::device_names();
                }
                self.maybe_auto_update();
            }
            MainEvent::Pause => {
                self.resumed = false;
                self.going_background();
            }
            MainEvent::ConfigChanged { .. } => self.update_ppp(),
            MainEvent::Destroy => return true,
            _ => {}
        }
        false
    }

    fn going_background(&mut self) {
        if self.is_recording() {
            self.stop_recording();
        }
        if let Some(c) = self.cam.as_mut() {
            c.close();
        }
        self.preview = None;
        self.configured = None;
        self.applied = None;
        self.yuv = None;
        self.shot = Shot::Idle;
        self.sensors.stop();
        self.save_settings();
    }

    fn check_permission(&mut self) {
        if android::has_permission(android::CAMERA) {
            self.perm = Perm::Granted;
        } else if !self.asked_perm {
            self.asked_perm = true;
            self.perm = Perm::Asking;
            android::request_permissions(&self.app, &[android::CAMERA, android::RECORD_AUDIO]);
        } else {
            self.perm = Perm::Denied { permanent: !android::should_show_rationale(android::CAMERA) };
        }
    }

    fn maybe_auto_update(&mut self) {
        if !self.settings.auto_update {
            return;
        }
        let now = Stamp::now().epoch_ms as u64 / 1000;
        if now.saturating_sub(self.settings.last_update_check) > 6 * 3600 {
            self.settings.last_update_check = now;
            self.save_settings();
            self.updater.check();
        }
    }

    // ------------------------------------------------------------------ Cámara

    fn camera_index(&self) -> Option<usize> {
        let cam = self.cam.as_ref()?;
        if let Some(i) = self.selected_cam
            && cam.cams.get(i).map(|c| c.is_front() == self.settings.front).unwrap_or(false)
        {
            return Some(i);
        }
        cam.default_index(self.settings.front)
    }

    pub fn main_index(&self) -> Option<usize> {
        self.cam.as_ref().and_then(|c| c.default_index(self.settings.front))
    }

    pub fn record_size(&self, info: &CamInfo) -> (i32, i32) {
        let (w, h) = self.settings.video_res.size();
        let sizes = info.sizes(camera::FMT_PRIVATE);
        if sizes.contains(&(w, h)) {
            return (w, h);
        }
        sizes
            .iter()
            .filter(|s| s.0 <= w && s.1 <= h && ((s.0 as f32 / s.1 as f32) - 16.0 / 9.0).abs() < 0.02)
            .copied()
            .next()
            .unwrap_or((1280, 720))
    }

    pub fn record_fps(&self, info: &CamInfo) -> i32 {
        let (w, h) = self.record_size(info);
        let want =
            if self.settings.video_kind == VideoKind::SlowMo { 60 } else { self.settings.video_fps as i32 };
        if want == 60 && info.supports_fps(w, h, 60) { 60 } else { 30 }
    }

    pub fn slowmo_supported(&self) -> bool {
        self.info()
            .map(|i| {
                let (w, h) = self.record_size(i);
                i.supports_fps(w, h, 60)
            })
            .unwrap_or(false)
    }

    fn desired_pipe(&self, info: &CamInfo, cam: usize) -> PipeKey {
        match self.settings.capture {
            Capture::Photo => {
                let preview = info
                    .pick_size(camera::FMT_PRIVATE, 4.0 / 3.0, 1440, 1080, 1440 * 1080)
                    .unwrap_or((1280, 960));
                let still = if self.settings.scene.uses_stacking() {
                    info.pick_size(camera::FMT_YUV, 4.0 / 3.0, 8192, 8192, 12_600_000)
                        .map(|(w, h)| Still::Yuv(w, h))
                        .unwrap_or(Still::None)
                } else {
                    let area = match self.settings.photo_res {
                        PhotoRes::Standard => 12_600_000,
                        PhotoRes::Max => 50_400_000,
                    };
                    info.pick_size(camera::FMT_JPEG, 4.0 / 3.0, 16384, 16384, area)
                        .map(|(w, h)| Still::Jpeg(w, h))
                        .unwrap_or(Still::None)
                };
                PipeKey { cam, preview, still, encoder: false }
            }
            Capture::Video => {
                let preview = info
                    .pick_size(camera::FMT_PRIVATE, 16.0 / 9.0, 1920, 1080, 1920 * 1080)
                    .unwrap_or((1280, 720));
                PipeKey { cam, preview, still: Still::None, encoder: self.rec.is_some() }
            }
        }
    }

    fn ensure_camera(&mut self) {
        if !self.resumed || self.perm != Perm::Granted || self.gfx.is_none() {
            return;
        }
        if let Some(t) = self.retry_at {
            if Instant::now() < t {
                return;
            }
            self.retry_at = None;
        }
        if self.cam.is_none() {
            match CameraCtl::new(self.shared.clone()) {
                Ok(c) => self.cam = Some(c),
                Err(e) => {
                    self.cam_status = Some(e);
                    self.retry_at = Some(Instant::now() + Duration::from_secs(3));
                    return;
                }
            }
        }
        let Some(idx) = self.camera_index() else {
            self.cam_status = Some("No se encontró ninguna cámara.".into());
            return;
        };
        // No cambiar de cámara ni de sesión a media foto apilada.
        if self.stackw.is_busy() {
            return;
        }
        {
            let cam = self.cam.as_mut().expect("cámara");
            if cam.current() != Some(idx) || !cam.is_open() {
                if let Err(e) = cam.open(idx) {
                    self.cam_status = Some(e);
                    self.retry_at = Some(Instant::now() + Duration::from_secs(2));
                    return;
                }
                self.configured = None;
                self.applied = None;
                self.preview = None;
            }
        }
        let info = match self.info() {
            Some(i) => i.clone(),
            None => return,
        };
        let key = self.desired_pipe(&info, idx);
        if self.configured != Some(key) {
            let encoder = if key.encoder { self.rec.as_ref().map(|r| r.window()) } else { None };
            let cfg = PipelineCfg { preview: key.preview, still: key.still, encoder };
            let jpeg: Arc<dyn JpegSink> = self.jpeg.clone();
            let yuv: Arc<dyn YuvSink> = self.stackw.sink.clone();
            let cam = self.cam.as_mut().expect("cámara");
            match cam.configure(&cfg, Some(jpeg), Some(yuv)) {
                Ok(y) => {
                    self.yuv = y;
                    self.configured = Some(key);
                    self.applied = None;
                    self.cam_status = None;
                    self.preview = None;
                    log::info!("Sesión: {key:?}");
                }
                Err(e) => {
                    log::error!("Configurar {key:?}: {e}");
                    if self.settings.photo_res == PhotoRes::Max && matches!(key.still, Still::Jpeg(..)) {
                        self.settings.photo_res = PhotoRes::Standard;
                        self.toast("La resolución máxima no está disponible; se usará la normal.");
                        return;
                    }
                    if key.encoder {
                        if let Some(mut r) = self.rec.take() {
                            r.stop();
                        }
                        self.toast("La cámara no aceptó grabar en esta resolución. Prueba con 1080p.");
                        return;
                    }
                    self.cam_status = Some(e);
                    self.retry_at = Some(Instant::now() + Duration::from_secs(2));
                    return;
                }
            }
        }
        self.update_repeating(false);
    }

    /// Manda el pedido continuo si cambió algo (o siempre, con `force`).
    fn update_repeating(&mut self, force: bool) {
        let Some(info) = self.info().cloned() else { return };
        if !self.cam.as_ref().map(|c| c.has_session()).unwrap_or(false) {
            return;
        }
        let purpose = if self.rec.is_some()
            && !self.rec_finishing
            && !self.rec.as_ref().map(|r| r.is_paused()).unwrap_or(false)
        {
            Purpose::Record
        } else {
            Purpose::Preview
        };
        let ctl = self.controls(&info, purpose);
        let changed = self.applied.as_ref().map(|(c, p)| c != &ctl || *p != purpose).unwrap_or(true);
        if force
            || (changed && (self.applied.is_none() || self.applied_at.elapsed() > Duration::from_millis(35)))
        {
            let Some(cam) = self.cam.as_mut() else { return };
            match cam.set_repeating(&ctl, purpose) {
                Ok(()) => {
                    self.applied = Some((ctl, purpose));
                    self.applied_at = Instant::now();
                }
                Err(e) => {
                    log::warn!("{e}");
                    self.applied = Some((ctl, purpose));
                    self.applied_at = Instant::now();
                }
            }
        }
    }

    fn ev_steps(info: &CamInfo, ev: f32) -> i32 {
        let step = if info.ae_step > 0.0 { info.ae_step } else { 1.0 / 3.0 };
        (ev / step).round() as i32
    }

    /// Ajustes de la cámara según escena, toques y ajustes del usuario.
    pub fn controls(&self, info: &CamInfo, purpose: Purpose) -> Controls {
        let s = &self.settings;
        let video = s.capture == Capture::Video;
        let mut c = Controls {
            preview_aspect: if video { 16.0 / 9.0 } else { 4.0 / 3.0 },
            zoom: self.zoom,
            ev: self.ev,
            video_stab: video && s.stabilization,
            jpeg_quality: s.jpeg_quality,
            ..Controls::default()
        };
        c.flash =
            if video { if s.flash == Flash::Torch { Flash::Torch } else { Flash::Off } } else { s.flash };
        if let Some(f) = &self.focus {
            c.point = Some(f.stream);
            c.af = Af::Single;
            c.ae_lock = f.locked;
        }
        if video {
            let fps = self.record_fps(info);
            c.fps = info.fps_range(fps, s.scene == Scene::Night);
        }
        match s.scene {
            Scene::Auto | Scene::Insects => {}
            Scene::Moon => {
                c.flash = Flash::Off;
                c.awb = val::AWB_MODE_DAYLIGHT;
                if info.manual_sensor() {
                    c.manual = Some((self.moon_exp, info.iso.0.max(50)));
                } else {
                    c.ev = info.ae_comp.0.max(Self::ev_steps(info, -3.0)) + self.ev;
                    if self.focus.is_none()
                        && let Some(uv) = self.analysis.bright_uv
                    {
                        c.point =
                            Some(camera::screen_to_stream(uv.0, uv.1, info.orientation, info.is_front()));
                    }
                }
                if info.can_manual_focus() && self.focus.is_none() {
                    c.af = Af::Manual(0.0);
                }
            }
            Scene::Sunset => {
                if info.awb_modes.contains(&val::AWB_MODE_CLOUDY_DAYLIGHT) {
                    c.awb = val::AWB_MODE_CLOUDY_DAYLIGHT;
                }
                c.ev = self.ev + Self::ev_steps(info, -0.7);
            }
            Scene::Night => {
                if !video {
                    c.fps = info.fps_ranges.iter().filter(|r| r.1 <= 30).min_by_key(|r| (r.0, -r.1)).copied();
                }
                c.high_quality = true;
                if video {
                    c.ev = self.ev + Self::ev_steps(info, 0.3);
                }
            }
            Scene::Pro => {
                if let Some(m) = self.pro.manual {
                    c.manual = Some(m);
                }
                if let Some(d) = self.pro.focus {
                    c.af = Af::Manual(d);
                }
                c.awb = self.pro.awb;
            }
        }
        if purpose == Purpose::Still {
            c.high_quality = true;
        }
        c
    }

    fn handle_device_error(&mut self, e: String) {
        self.toast(e);
        if self.is_recording() {
            self.stop_recording();
        }
        if let Some(c) = self.cam.as_mut() {
            c.close();
        }
        self.configured = None;
        self.applied = None;
        self.preview = None;
        self.shot = Shot::Idle;
        self.retry_at = Some(Instant::now() + Duration::from_millis(1500));
    }

    // ------------------------------------------------------------------ Disparo

    fn device_orientation(&self) -> i32 {
        self.sensors.motion.snapped.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn feedback(&mut self) {
        if self.settings.haptics {
            android::vibrate_click();
        }
        if self.settings.shutter_sound {
            android::sound_play(android::Sound::Shutter);
        }
        self.flash_at = Some(Instant::now());
        self.want_thumb = true;
    }

    fn shutter(&mut self) {
        if self.perm != Perm::Granted || self.cam.as_ref().map(|c| !c.has_session()).unwrap_or(true) {
            return;
        }
        if self.settings.capture == Capture::Video {
            if self.rec_finishing {
                return;
            }
            if self.is_recording() {
                self.stop_recording();
            } else {
                self.start_recording();
            }
            return;
        }
        match self.shot {
            Shot::Countdown { .. } => {
                self.shot = Shot::Idle; // tocar otra vez cancela
                return;
            }
            Shot::Idle => {}
            _ => return,
        }
        if self.stackw.is_busy() {
            self.toast("Espera, todavía se está procesando la foto anterior.");
            return;
        }
        if self.settings.timer_s > 0 {
            self.shot = Shot::Countdown {
                until: Instant::now() + Duration::from_secs(self.settings.timer_s as u64),
                total: self.settings.timer_s,
            };
            return;
        }
        self.take_photo();
    }

    fn take_photo(&mut self) {
        let Some(info) = self.info().cloned() else { return };
        if self.settings.scene.uses_stacking() {
            self.start_stack(&info);
            return;
        }
        let count =
            if self.settings.scene == Scene::Insects { self.settings.burst_count.max(1) as usize } else { 1 };
        let ctl = self.controls(&info, Purpose::Preview);
        let flash_needed =
            matches!(self.settings.flash, Flash::Auto | Flash::On) && info.flash && ctl.manual.is_none();
        if flash_needed {
            let mut c = ctl;
            c.ae_trigger = val::AE_PRECAPTURE_START;
            let af_locked = matches!(c.af, Af::Continuous) && info.has_autofocus();
            if af_locked {
                c.af_trigger = val::AF_TRIGGER_START;
            }
            if let Some(cam) = self.cam.as_mut()
                && let Err(e) = cam.capture(&[(c, Purpose::Preview)])
            {
                self.toast(e);
                return;
            }
            self.shot = Shot::Precapture { since: Instant::now(), count, af_locked };
        } else {
            self.fire_jpeg(count, false);
        }
    }

    fn fire_jpeg(&mut self, count: usize, unlock_af: bool) {
        let Some(info) = self.info().cloned() else { return };
        if !self.cam.as_ref().map(|c| c.has_still_output()).unwrap_or(false) {
            self.toast("Esta cámara no permite fotos en este modo.");
            self.shot = Shot::Idle;
            return;
        }
        let mut c = self.controls(&info, Purpose::Still);
        c.jpeg_orientation =
            camera::jpeg_orientation(info.orientation, self.device_orientation(), info.is_front());
        // Insectos: velocidad rápida para congelar el movimiento (si el sensor lo permite).
        if self.settings.scene == Scene::Insects && info.manual_sensor() && c.manual.is_none() {
            let live = self.live();
            let fast = 2_000_000i64; // 1/500 s
            if live.exposure_ns > fast && live.iso > 0 {
                let iso = (live.iso as i64 * live.exposure_ns / fast).min(info.iso.1 as i64) as i32;
                c.manual = Some((fast, iso));
            }
        }
        let reqs: Vec<(Controls, Purpose)> = (0..count).map(|_| (c.clone(), Purpose::Still)).collect();
        self.jpeg.expect(count);
        let res = self.cam.as_mut().map(|cam| cam.capture(&reqs));
        match res {
            Some(Ok(())) => {
                self.feedback();
                self.shot = Shot::Capturing { since: Instant::now(), remaining: count };
            }
            Some(Err(e)) => {
                self.toast(e);
                self.shot = Shot::Idle;
            }
            None => self.shot = Shot::Idle,
        }
        // Soltar el enfoque que se bloqueó para el disparo con flash.
        if unlock_af {
            let mut cancel = self.controls(&info, Purpose::Preview);
            cancel.af_trigger = val::AF_TRIGGER_CANCEL;
            if let Some(cam) = self.cam.as_mut() {
                let _ = cam.capture(&[(cancel, Purpose::Preview)]);
            }
        }
    }

    fn start_stack(&mut self, info: &CamInfo) {
        let Some(reader) = self.yuv.clone() else {
            self.toast("La cámara aún se está preparando.");
            return;
        };
        let live = self.live();
        let scene = self.settings.scene;
        let steady = self.sensors.motion.is_steady();
        let (frames, recipe, suffix) = match scene {
            Scene::Night => (if steady { 12 } else { 8 }, Recipe::Night, "NOCHE"),
            Scene::Sunset => (6, Recipe::Sunset, "ATARDECER"),
            _ => (10, Recipe::Moon, "LUNA"),
        };
        let mut c = self.controls(info, Purpose::Still);
        c.high_quality = false;
        c.minimal_nr = scene == Scene::Moon;
        let t_ae = live.exposure_ns.max(1_000_000);
        let iso_ae = live.iso.max(info.iso.0);
        if info.manual_sensor() && scene != Scene::Moon && c.manual.is_none() {
            let product = (t_ae as f64) * (iso_ae as f64);
            let (product, t_max) = match scene {
                Scene::Night => (product * 1.4, if steady { 500_000_000 } else { 125_000_000 }),
                _ => (product * 0.5, 33_000_000),
            };
            let t_max = t_max.min(info.exposure.1);
            let mut t = (t_ae as f64).min(t_max as f64);
            if scene == Scene::Night {
                // De noche: más tiempo y menos ISO (el apilado ya quita el ruido).
                t = t_max as f64;
                let min_iso_t = product / info.iso.1 as f64;
                t = t.max(min_iso_t.min(t_max as f64));
                let need = product / info.iso.0 as f64;
                t = t.min(need.max(t_ae as f64 * 0.5));
            }
            let mut iso = product / t;
            if iso < info.iso.0 as f64 {
                iso = info.iso.0 as f64;
                t = (product / iso).max(info.exposure.0 as f64);
            }
            c.manual = Some((t as i64, (iso.round() as i32).clamp(info.iso.0, info.iso.1)));
        } else if !info.manual_sensor() {
            c.ae_lock = true;
            if scene == Scene::Sunset {
                c.ev = self.ev + Self::ev_steps(info, -1.0);
            }
        }
        // Enfoque fijo durante la ráfaga para que todas las tomas coincidan.
        if info.can_manual_focus() && matches!(c.af, Af::Continuous | Af::Single) && live.focus_dist > 0.0 {
            c.af = Af::Manual(live.focus_dist);
        }
        let exposure = c.manual.map(|m| m.0).unwrap_or(t_ae);
        let st = Stamp::now();
        let (make, model) = self.device_names.clone();
        let exif = ExifInfo {
            make,
            model,
            software: format!("Lente {}", crate::version::CURRENT),
            datetime: st.exif(),
            orientation_deg: camera::jpeg_orientation(
                info.orientation,
                self.device_orientation(),
                info.is_front(),
            ),
            exposure_ns: Some(exposure),
            iso: c.manual.map(|m| m.1).or(Some(iso_ae)),
            f_number: Some(info.aperture),
            focal_mm: Some(info.focal),
        };
        let per_frame = Duration::from_nanos(exposure.max(33_000_000) as u64) + Duration::from_millis(250);
        let job = StackJob {
            frames,
            recipe,
            exif,
            name: format!("IMG_{}_{}.jpg", st.file_part(), suffix),
            date_ms: st.epoch_ms,
            quality: self.settings.jpeg_quality,
            reader,
            timeout: per_frame * frames as u32 + Duration::from_secs(4),
        };
        self.stackw.submit(job);
        let reqs: Vec<(Controls, Purpose)> = (0..frames).map(|_| (c.clone(), Purpose::Still)).collect();
        if let Some(Err(e)) = self.cam.as_mut().map(|cam| cam.capture(&reqs)) {
            self.toast(e);
        }
        self.feedback();
        self.shot = Shot::Stacking { since: Instant::now(), done: 0, total: frames };
    }

    fn update_shot(&mut self) {
        let now = Instant::now();
        match self.shot {
            Shot::Countdown { until, .. } if now >= until => {
                self.shot = Shot::Idle;
                self.take_photo();
            }
            Shot::Precapture { since, count, af_locked } => {
                let live = self.live();
                let ae_ok = matches!(
                    live.ae_state,
                    val::AE_STATE_CONVERGED | val::AE_STATE_FLASH_REQUIRED | val::AE_STATE_LOCKED
                );
                let af_ok = matches!(
                    live.af_state,
                    val::AF_STATE_FOCUSED_LOCKED | val::AF_STATE_NOT_FOCUSED_LOCKED | val::AF_STATE_INACTIVE
                );
                let waited = since.elapsed();
                if (waited > Duration::from_millis(250)
                    && ae_ok
                    && af_ok
                    && live.ae_state != val::AE_STATE_PRECAPTURE)
                    || waited > Duration::from_millis(1600)
                {
                    self.fire_jpeg(count, af_locked);
                }
            }
            Shot::Capturing { since, .. } if since.elapsed() > Duration::from_secs(8) => {
                self.shot = Shot::Idle
            }
            Shot::Stacking { since, .. }
                if !self.stackw.is_busy() && since.elapsed() > Duration::from_secs(1) =>
            {
                self.shot = Shot::Idle
            }
            _ => {}
        }
        // El enfoque por toque vuelve a automático tras unos segundos (salvo si está bloqueado).
        if let Some(f) = self.focus
            && !f.locked
            && f.at.elapsed() > Duration::from_secs(8)
            && matches!(self.shot, Shot::Idle)
            && !self.is_recording()
        {
            self.focus = None;
        }
    }

    // ------------------------------------------------------------------ Video

    fn start_recording(&mut self) {
        let Some(info) = self.info().cloned() else { return };
        if self.settings.audio
            && self.settings.video_kind == VideoKind::Normal
            && !android::has_permission(android::RECORD_AUDIO)
        {
            android::request_permissions(&self.app, &[android::RECORD_AUDIO]);
            self.toast("Este video va sin sonido: falta el permiso del micrófono.");
        }
        let (w, h) = self.record_size(&info);
        let fps = self.record_fps(&info);
        if self.settings.video_kind == VideoKind::SlowMo && fps < 60 {
            self.toast("Tu cámara no permite 60 cps en este tamaño; la cámara lenta no está disponible.");
            return;
        }
        let cfg = RecordCfg {
            w,
            h,
            fps,
            hevc: self.settings.hevc,
            audio: self.settings.audio,
            kind: self.settings.video_kind,
            timelapse_factor: self.settings.timelapse_factor,
            orientation: camera::jpeg_orientation(
                info.orientation,
                self.device_orientation(),
                info.is_front(),
            ),
            clock_boottime: info.ts_realtime,
        };
        match Recorder::start(cfg, self.bus.clone()) {
            Ok(r) => {
                self.rec = Some(r);
                self.rec_finishing = false;
                self.configured = None; // la sesión necesita la superficie del codificador
                if self.settings.shutter_sound {
                    android::sound_play(android::Sound::StartRecording);
                }
                if self.settings.haptics {
                    android::vibrate_click();
                }
            }
            Err(e) => self.toast(e),
        }
    }

    fn stop_recording(&mut self) {
        if self.rec.is_none() || self.rec_finishing {
            return;
        }
        // Primero la cámara deja de mandar cuadros al codificador.
        if let (Some(info), Some(cam)) = (self.info().cloned(), self.cam.as_ref())
            && cam.has_session()
        {
            let ctl = self.controls(&info, Purpose::Preview);
            if let Some(cam) = self.cam.as_mut() {
                let _ = cam.set_repeating(&ctl, Purpose::Preview);
            }
            self.applied = Some((ctl, Purpose::Preview));
        }
        if let Some(r) = self.rec.as_mut() {
            r.stop();
        }
        self.rec_finishing = true;
        self.want_thumb = true;
        if self.settings.shutter_sound {
            android::sound_play(android::Sound::StopRecording);
        }
    }

    fn toggle_pause(&mut self) {
        let Some(r) = self.rec.as_mut() else { return };
        if self.rec_finishing {
            return;
        }
        if r.is_paused() {
            r.resume();
        } else {
            r.pause();
        }
        self.applied = None; // cambia el pedido (con o sin codificador)
    }

    // ------------------------------------------------------------------ Análisis de la escena

    fn analyze(&mut self, px: &[u8], w: usize, h: usize) {
        let mut a = Analysis { valid: true, ..Default::default() };
        let n = (w * h) as f32;
        let mut lumas = Vec::with_capacity(w * h);
        let (mut sr, mut sb) = (0.0f32, 0.0f32);
        let (mut top, mut bottom) = (0.0f32, 0.0f32);
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                let (r, g, b) = (px[o] as f32, px[o + 1] as f32, px[o + 2] as f32);
                let l = 0.299 * r + 0.587 * g + 0.114 * b;
                lumas.push(l);
                sr += r;
                sb += b;
                if y < h / 2 {
                    top += l
                } else {
                    bottom += l
                }
                let bin = ((l / 256.0) * a.hist.len() as f32) as usize;
                a.hist[bin.min(a.hist.len() - 1)] += 1.0;
            }
        }
        let peak = a.hist.iter().cloned().fold(1.0, f32::max);
        for v in a.hist.iter_mut() {
            *v /= peak;
        }
        a.mean = lumas.iter().sum::<f32>() / n;
        a.warm = sr / sb.max(1.0);
        a.top_vs_bottom = top / bottom.max(1.0);
        a.dark_frac = lumas.iter().filter(|l| **l < 25.0).count() as f32 / n;
        let mut sorted = lumas.clone();
        sorted.sort_by(|p, q| p.total_cmp(q));
        a.max = *sorted.last().unwrap_or(&0.0);
        a.p_bright = sorted[((sorted.len() as f32 * 0.997) as usize).min(sorted.len() - 1)];
        // Centro de la zona más brillante (la luna).
        let thr = a.max * 0.85;
        let (mut cx, mut cy, mut cnt) = (0.0f32, 0.0f32, 0.0f32);
        for y in 0..h {
            for x in 0..w {
                if lumas[y * w + x] >= thr && a.max > 60.0 {
                    cx += x as f32 + 0.5;
                    cy += y as f32 + 0.5;
                    cnt += 1.0;
                }
            }
        }
        a.bright_frac = lumas.iter().filter(|l| **l >= a.max * 0.6 && a.max > 60.0).count() as f32 / n;
        if cnt > 0.0 {
            a.bright_uv = Some((cx / cnt / w as f32, cy / cnt / h as f32));
        }
        self.analysis = a;

        // Lazo de exposición de la luna (con control manual del sensor).
        if self.settings.scene == Scene::Moon
            && let Some(info) = self.info().cloned()
            && info.manual_sensor()
            && a.max > 30.0
        {
            let step = if info.ae_step > 0.0 { info.ae_step } else { 1.0 / 3.0 };
            let target = (205.0 * 2f32.powf(self.ev as f32 * step * 0.5)).clamp(80.0, 245.0);
            let cur = a.p_bright.max(1.0);
            let mut k = (target / cur).powf(1.6).clamp(0.5, 1.8);
            if cur >= 252.0 {
                k = 0.55;
            }
            if (k - 1.0).abs() > 0.06 {
                let max_t = info.exposure.1.min(50_000_000);
                self.moon_exp = ((self.moon_exp as f32 * k) as i64).clamp(info.exposure.0, max_t);
            }
        }

        // Sugerencias de escena (solo en Auto).
        let suggested =
            if self.settings.suggestions && self.settings.scene == Scene::Auto && !self.is_recording() {
                let live = self.live();
                if a.dark_frac > 0.80 && a.max > 170.0 && a.bright_frac > 0.0005 && a.bright_frac < 0.12 {
                    Some(Scene::Moon)
                } else if a.mean < 40.0 || (live.iso >= 1600 && live.exposure_ns >= 30_000_000) {
                    Some(Scene::Night)
                } else if a.warm > 1.35 && a.mean > 50.0 && a.mean < 200.0 && a.top_vs_bottom > 1.1 {
                    Some(Scene::Sunset)
                } else if live.focus_dist >= 6.0
                    && matches!(live.af_state, val::AF_STATE_PASSIVE_FOCUSED | val::AF_STATE_FOCUSED_LOCKED)
                {
                    Some(Scene::Insects)
                } else {
                    None
                }
            } else {
                None
            };
        let dismissed =
            self.dismissed.filter(|(_, at)| at.elapsed() < Duration::from_secs(90)).map(|(s, _)| s);
        match (suggested, self.suggestion) {
            (Some(s), _) if Some(s) == dismissed => self.suggestion = None,
            (Some(s), Some((cur, _))) if cur == s => {}
            (Some(s), _) => self.suggestion = Some((s, Instant::now())),
            (None, _) => self.suggestion = None,
        }
    }

    // ------------------------------------------------------------------ Acciones de la interfaz

    pub fn set_scene(&mut self, scene: Scene) {
        if self.is_recording() || self.stackw.is_busy() {
            return;
        }
        self.settings.scene = scene;
        self.focus = None;
        self.ev = 0;
        self.hint_at = Some(Instant::now());
        self.suggestion = None;
        let range = self.info().map(|i| i.zoom).unwrap_or((1.0, 1.0));
        self.zoom = match scene {
            Scene::Insects => 2.0f32.clamp(range.0, range.1),
            Scene::Moon => 4.0f32.clamp(range.0, range.1),
            _ => 1.0f32.clamp(range.0, range.1),
        };
        if scene == Scene::Moon {
            self.moon_exp = 1_000_000;
        }
        self.save_settings();
    }

    fn handle_actions(&mut self) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            self.redraw = true;
            match a {
                Action::Shutter => self.shutter(),
                Action::SetScene(s) => self.set_scene(s),
                Action::SetCapture(c) => {
                    if !self.is_recording() && !self.stackw.is_busy() && self.settings.capture != c {
                        self.settings.capture = c;
                        self.focus = None;
                        if c == Capture::Video && self.settings.flash != Flash::Torch {
                            self.settings.flash = Flash::Off;
                        }
                        self.hint_at = Some(Instant::now());
                        self.save_settings();
                    }
                }
                Action::SwitchCamera => {
                    if !self.is_recording() && !self.stackw.is_busy() {
                        self.settings.front = !self.settings.front;
                        self.selected_cam = None;
                        self.zoom = 1.0;
                        self.focus = None;
                        self.save_settings();
                    }
                }
                Action::CycleFlash => {
                    self.settings.flash = if self.settings.capture == Capture::Video {
                        if self.settings.flash == Flash::Torch { Flash::Off } else { Flash::Torch }
                    } else {
                        self.settings.flash.next_photo()
                    };
                    let f = self.settings.flash;
                    self.toast(f.label());
                    self.save_settings();
                }
                Action::CycleTimer => {
                    self.settings.timer_s = match self.settings.timer_s {
                        0 => 3,
                        3 => 10,
                        _ => 0,
                    };
                    let t = self.settings.timer_s;
                    self.toast(if t == 0 {
                        "Temporizador apagado".to_string()
                    } else {
                        format!("Temporizador: {t} s")
                    });
                    self.save_settings();
                }
                Action::ToggleGrid => {
                    self.settings.grid = !self.settings.grid;
                    self.save_settings();
                }
                Action::CycleVideoRes => {
                    if !self.is_recording() {
                        use crate::settings::VideoRes::*;
                        let info = self.info().cloned();
                        let can = |r: crate::settings::VideoRes| {
                            info.as_ref()
                                .map(|i| i.sizes(camera::FMT_PRIVATE).contains(&r.size()))
                                .unwrap_or(false)
                        };
                        let order = [Fhd1080, Uhd2160, Hd720];
                        let cur = order.iter().position(|r| *r == self.settings.video_res).unwrap_or(0);
                        for k in 1..=order.len() {
                            let r = order[(cur + k) % order.len()];
                            if can(r) || r == Fhd1080 {
                                self.settings.video_res = r;
                                break;
                            }
                        }
                        let fps_now = info.as_ref().map(|i| self.record_fps(i)).unwrap_or(30);
                        let label = format!("{} · {} cps", self.settings.video_res.label(), fps_now);
                        self.toast(label);
                        self.save_settings();
                    }
                }
                Action::CycleVideoKind => {
                    if !self.is_recording() {
                        self.settings.video_kind = match self.settings.video_kind {
                            VideoKind::Normal => VideoKind::Timelapse,
                            VideoKind::Timelapse => {
                                if self.slowmo_supported() {
                                    VideoKind::SlowMo
                                } else {
                                    VideoKind::Normal
                                }
                            }
                            VideoKind::SlowMo => VideoKind::Normal,
                        };
                        let msg = match self.settings.video_kind {
                            VideoKind::Normal => "Video normal".to_string(),
                            VideoKind::Timelapse => {
                                format!("Timelapse ×{} (sin sonido)", self.settings.timelapse_factor)
                            }
                            VideoKind::SlowMo => "Cámara lenta ×2 (60 cps, sin sonido)".to_string(),
                        };
                        self.toast(msg);
                        self.save_settings();
                    }
                }
                Action::ToggleAudio => {
                    if !self.is_recording() {
                        self.settings.audio = !self.settings.audio;
                        let a = self.settings.audio;
                        self.toast(if a { "Sonido activado" } else { "Sonido desactivado" });
                        self.save_settings();
                    }
                }
                Action::TogglePause => self.toggle_pause(),
                Action::FocusAt(u, v) | Action::LockAt(u, v) => {
                    let locked = matches!(a, Action::LockAt(..));
                    if let Some(info) = self.info().cloned() {
                        let stream = camera::screen_to_stream(u, v, info.orientation, info.is_front());
                        self.focus = Some(Focus { uv: (u, v), stream, at: Instant::now(), locked });
                        // Primero el pedido continuo en modo de enfoque por toque; luego el disparo
                        // del enfoque (si no, el modo continuo lo cancela).
                        self.update_repeating(true);
                        if info.has_autofocus() {
                            let mut c = self.controls(&info, Purpose::Preview);
                            c.af_trigger = val::AF_TRIGGER_START;
                            if let Some(cam) = self.cam.as_mut() {
                                let _ = cam.capture(&[(c, Purpose::Preview)]);
                            }
                        }
                        if locked {
                            self.toast("Enfoque y exposición bloqueados");
                        }
                    }
                }
                Action::SetEv(e) => {
                    let r = self.info().map(|i| i.ae_comp).unwrap_or((0, 0));
                    self.ev = e.clamp(r.0, r.1);
                    if let Some(f) = self.focus.as_mut() {
                        f.at = Instant::now();
                    }
                }
                Action::ZoomMul(k) => {
                    let r = self.info().map(|i| i.zoom).unwrap_or((1.0, 1.0));
                    self.zoom = (self.zoom * k).clamp(r.0, r.1);
                }
                Action::Lens(idx, z) => {
                    if !self.is_recording() {
                        self.selected_cam = idx;
                        self.zoom = z;
                        self.focus = None;
                    } else if idx == self.selected_cam {
                        self.zoom = z;
                    }
                }
                Action::OpenGallery => match &self.last_media {
                    Some((uri, mime)) => android::view_media(&self.app, uri.clone(), mime),
                    None => android::open_gallery(&self.app),
                },
                Action::OpenSettings => self.screen = Screen::Settings,
                Action::CloseSettings => {
                    self.screen = Screen::Camera;
                    self.save_settings();
                }
                Action::SettingsChanged => {
                    self.settings = self.settings.clone().sanitized();
                    self.save_settings();
                }
                Action::CheckUpdate => {
                    self.settings.last_update_check = Stamp::now().epoch_ms as u64 / 1000;
                    self.save_settings();
                    self.updater.check();
                }
                Action::DownloadUpdate => self.updater.download(&self.app),
                Action::OpenUrl(u) => android::open_url(&self.app, &u),
                Action::RequestPermission => {
                    if matches!(self.perm, Perm::Denied { permanent: true }) {
                        android::open_app_settings(&self.app);
                    } else {
                        android::request_permissions(&self.app, &[android::CAMERA, android::RECORD_AUDIO]);
                    }
                }
                Action::AcceptSuggestion(s) => self.set_scene(s),
                Action::DismissSuggestion(s) => {
                    self.dismissed = Some((s, Instant::now()));
                    self.suggestion = None;
                }
                Action::ProManual(m) => self.pro.manual = m,
                Action::ProFocus(f) => self.pro.focus = f,
                Action::ProAwb(w) => self.pro.awb = w,
                Action::ProParam(p) => self.pro.param = p,
            }
        }
    }

    // ------------------------------------------------------------------ Dibujo

    fn compute_layout(&self, w_px: i32, h_px: i32) -> Layout {
        let ppp = self.ppp;
        let screen =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w_px as f32 / ppp, h_px as f32 / ppp));
        let cr = self.app.content_rect();
        let mut safe = screen;
        if cr.right > cr.left && cr.bottom > cr.top {
            safe = egui::Rect::from_min_max(
                egui::pos2(cr.left as f32 / ppp, cr.top as f32 / ppp),
                egui::pos2(cr.right as f32 / ppp, cr.bottom as f32 / ppp),
            )
            .intersect(screen);
        }
        let top_bar = egui::Rect::from_min_size(safe.min, egui::vec2(safe.width(), 52.0));
        let aspect = if self.settings.capture == Capture::Video { 16.0 / 9.0 } else { 4.0 / 3.0 };
        let shutter = egui::pos2(safe.center().x, safe.max.y - 72.0);
        let modes = egui::Rect::from_center_size(
            egui::pos2(safe.center().x, shutter.y - 70.0),
            egui::vec2(safe.width(), 34.0),
        );
        let scenes = egui::Rect::from_center_size(
            egui::pos2(safe.center().x, modes.center().y - 52.0),
            egui::vec2(safe.width(), 58.0),
        );
        let mut pw = safe.width();
        let mut ph = pw * aspect;
        let avail = safe.max.y - top_bar.max.y;
        if ph > avail {
            ph = avail;
            pw = ph / aspect;
        }
        let preview = egui::Rect::from_min_size(
            egui::pos2(safe.center().x - pw / 2.0, top_bar.max.y),
            egui::vec2(pw, ph),
        );
        let overlay_bottom = preview.max.y.min(scenes.min.y - 6.0);
        Layout { screen, safe, top_bar, preview, scenes, modes, shutter, overlay_bottom }
    }

    fn render(&mut self) {
        let Some((w, h)) = self.gfx.as_ref().filter(|g| g.has_surface()).map(|g| g.size) else {
            return;
        };
        if w <= 0 || h <= 0 {
            return;
        }
        self.layout = self.compute_layout(w, h);
        let ppp = self.ppp;
        let cur_gen = self.cam.as_ref().map(|c| c.generation());
        let preview = self.preview.filter(|p| Some(p.generation) == cur_gen);
        let info = self.info().cloned();
        let scene = self.settings.scene;
        let video = self.settings.capture == Capture::Video;
        let want_analysis = self.analysis_at.elapsed() > Duration::from_millis(200);
        let want_thumb = self.want_thumb;
        let mut analysis_px = None;
        let mut thumb_px = None;
        {
            let gfx = self.gfx.as_mut().expect("gfx");
            gfx.begin_frame();
            if let (Some(buf), Some(info)) = (preview, info.as_ref()) {
                let (ms, mt) = camera::stream_transform(info.orientation, info.is_front());
                let r = self.layout.preview;
                let style = PreviewStyle {
                    rect: [r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp],
                    ms,
                    mt,
                    peaking: self.settings.peaking
                        || scene == Scene::Insects
                        || (scene == Scene::Pro && self.pro.focus.is_some()),
                    zebra: self.settings.zebra,
                };
                if self.screen == Screen::Camera {
                    gfx.draw_preview(&buf, &style);
                }
                let (aw, ah) = if video { (36, 64) } else { (48, 64) };
                if want_analysis {
                    analysis_px = gfx.read_small(&buf, &style, aw, ah).map(|p| (p, aw as usize, ah as usize));
                }
                if want_thumb {
                    let (tw, th) = if video { (108, 192) } else { (144, 192) };
                    thumb_px = gfx.read_small(&buf, &style, tw, th).map(|p| (p, tw as usize, th as usize));
                }
            }
        }
        if let Some((px, aw, ah)) = analysis_px {
            self.analysis_at = Instant::now();
            self.analyze(&px, aw, ah);
        }
        if let Some((px, tw, th)) = thumb_px {
            self.want_thumb = false;
            let img = egui::ColorImage::from_rgba_unmultiplied([tw, th], &px);
            self.thumb = Some(self.egui.load_texture("miniatura", img, egui::TextureOptions::LINEAR));
        }

        // Interfaz
        let mut raw = egui::RawInput {
            screen_rect: Some(self.layout.screen),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.touch.events),
            focused: true,
            max_texture_side: self.gfx.as_ref().map(|g| g.painter.max_texture_side()),
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let ctx = self.egui.clone();
        let out = ctx.run(raw, |ctx| crate::ui::draw(self, ctx));
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        if let Some(gfx) = self.gfx.as_mut() {
            gfx.paint_ui(out.pixels_per_point, &prims, &out.textures_delta);
            gfx.swap();
        }
        self.repaint_at = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| Instant::now() + v.repaint_delay.min(Duration::from_secs(10)));
        self.redraw = false;
        self.handle_actions();
    }

    fn animating(&self) -> bool {
        self.is_recording()
            || !matches!(self.shot, Shot::Idle)
            || self.flash_at.map(|t| t.elapsed() < Duration::from_millis(400)).unwrap_or(false)
            || self.toasts.iter().any(|(_, t)| t.elapsed() < Duration::from_secs(3))
            || matches!(self.updater.get(), UpdState::Checking | UpdState::Downloading { .. })
    }

    fn poll_timeout(&self) -> Duration {
        if self.redraw || !self.touch.events.is_empty() {
            return Duration::ZERO;
        }
        let mut t = LONG_WAIT;
        if self.animating() {
            t = t.min(Duration::from_millis(33));
        }
        if let Some(at) = self.repaint_at {
            t = t.min(at.saturating_duration_since(Instant::now()));
        }
        if self.retry_at.is_some() {
            t = t.min(Duration::from_millis(250));
        }
        t
    }

    fn process_input(&mut self) {
        let app = self.app.clone();
        let Ok(mut iter) = app.input_events_iter() else { return };
        loop {
            let more = iter.next(|ev| match ev {
                InputEvent::MotionEvent(m) => {
                    self.touch.motion(m, self.ppp);
                    self.redraw = true;
                    InputStatus::Handled
                }
                InputEvent::KeyEvent(k) => self.on_key(k),
                _ => InputStatus::Unhandled,
            });
            if !more {
                break;
            }
        }
    }

    fn on_key(&mut self, k: &KeyEvent) -> InputStatus {
        match k.key_code() {
            Keycode::VolumeUp | Keycode::VolumeDown | Keycode::Camera
                if self.settings.volume_shutter
                    && self.screen == Screen::Camera
                    && self.perm == Perm::Granted =>
            {
                if k.action() == KeyAction::Down && k.repeat_count() == 0 {
                    self.actions.push(Action::Shutter);
                    self.redraw = true;
                }
                InputStatus::Handled
            }
            Keycode::Back => {
                if self.screen == Screen::Settings {
                    if k.action() == KeyAction::Up {
                        self.actions.push(Action::CloseSettings);
                        self.redraw = true;
                    }
                    InputStatus::Handled
                } else if self.is_recording() {
                    if k.action() == KeyAction::Up {
                        self.actions.push(Action::Shutter);
                        self.redraw = true;
                    }
                    InputStatus::Handled
                } else {
                    InputStatus::Unhandled
                }
            }
            _ => InputStatus::Unhandled,
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.redraw = true;
            match ev {
                AppEvent::Saved { uri, mime, video, name } => {
                    log::info!("Guardado: {name}");
                    self.last_media = Some((uri, mime));
                    if video {
                        self.toast("Video guardado en la galería");
                    }
                }
                AppEvent::Error(m) | AppEvent::Info(m) => self.toast(m),
                AppEvent::JpegArrived => {
                    if let Shot::Capturing { since, remaining } = self.shot {
                        self.shot = if remaining <= 1 {
                            Shot::Idle
                        } else {
                            Shot::Capturing { since, remaining: remaining - 1 }
                        };
                    }
                }
                AppEvent::StackProgress { done, total } => {
                    if let Shot::Stacking { since, .. } = self.shot {
                        self.shot = Shot::Stacking { since, done, total };
                    }
                }
                AppEvent::StackFinished { ok } => {
                    if matches!(self.shot, Shot::Stacking { .. }) {
                        self.shot = Shot::Idle;
                    }
                    if ok {
                        self.toast("Foto lista");
                    }
                }
                AppEvent::RecordingFinished { ok, message } => {
                    self.rec = None;
                    self.rec_finishing = false;
                    self.configured = None; // quitar la superficie del codificador
                    if let Some(m) = message {
                        self.toast(m);
                    } else if !ok {
                        self.toast("La grabación falló.");
                    }
                }
                AppEvent::UpdateChanged => {
                    if let UpdState::Available(r) = self.updater.get()
                        && !self.update_announced
                    {
                        self.update_announced = true;
                        self.toast(format!(
                            "Hay una versión nueva: {}. Ve a Ajustes ▸ Actualizaciones.",
                            r.version
                        ));
                    }
                }
            }
        }
    }

    fn tick(&mut self) {
        if let Some(e) = self.cam.as_ref().and_then(|c| c.take_error()) {
            self.handle_device_error(e);
        }
        if let Some(c) = self.cam.as_mut() {
            c.reap();
        }
        self.ensure_camera();
        if let Some(c) = self.cam.as_mut()
            && let Some(b) = c.poll_preview()
        {
            self.preview = Some(b);
            self.redraw = true;
        }
        self.drain_events();
        self.update_shot();
        if !self.actions.is_empty() {
            self.handle_actions();
        }
        let due = self.repaint_at.map(|t| Instant::now() >= t).unwrap_or(false);
        if self.redraw || due || self.animating() {
            self.render();
        }
    }

    fn shutdown(&mut self) {
        if let Some(mut r) = self.rec.take() {
            r.join();
        }
        if let Some(c) = self.cam.as_mut() {
            c.close();
        }
        self.cam = None;
        self.sensors.stop();
        self.save_settings();
        self.gfx = None;
    }
}

pub fn run(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("Lente"),
    );
    std::panic::set_hook(Box::new(|info| log::error!("Error interno: {info}")));
    android::init(&app);
    android::sound_init(&app);
    app.set_window_flags(WindowManagerFlags::KEEP_SCREEN_ON, WindowManagerFlags::empty());
    let mut state = App::new(app.clone());
    let mut quit = false;
    while !quit {
        let timeout = state.poll_timeout();
        app.poll_events(Some(timeout), |ev| {
            if let PollEvent::Main(m) = ev
                && state.on_main_event(m)
            {
                quit = true;
            }
        });
        state.process_input();
        if !quit {
            state.tick();
        }
    }
    state.shutdown();
}
