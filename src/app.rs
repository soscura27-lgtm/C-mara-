//! Estado de la app y ciclo principal: vida de la actividad, cámara, disparo, grabación,
//! análisis de escena y dibujo.

use crate::android;
use crate::bus::{AppEvent, Bus};
use crate::camera::{
    self, Af, CamInfo, CameraCtl, Controls, PipelineCfg, PreviewBuf, Purpose, Shared, Sinks, Still,
    YuvReader, val,
};
use crate::color::Profile;
use crate::dng::DngInfo;
use crate::exif::ExifInfo;
use crate::gfx::{Gfx, PreviewStyle};
use crate::imaging::Recipe;
use crate::input::TouchInput;
use crate::recorder::{RecordCfg, Recorder};
use crate::sensors::Sensors;
use crate::settings::{Capture, Flash, PhotoRes, Scene, Settings, StabMode, VideoKind};
use crate::stab::{self, CamGeom};
use crate::stacker::{StackJob, StackMode, StackWorker};
use crate::storage::{JpegReceiver, RawReceiver, Saver, Stamp};
use crate::update::{UpdState, Updater};
use crate::vstab::{self, Motion, PathStab, PhaseCorr};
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
    Diagnostics,
    Tutorial,
}

/// Estado del tutorial.
#[derive(Clone, Debug)]
pub struct Tut {
    /// Tema abierto (índice en `tutorial::TOPICS`).
    pub idx: usize,
    /// Mostrando la lista de temas.
    pub index: bool,
    /// Pasos ya mostrados (se enseñan de uno en uno).
    pub steps: usize,
    /// Se pidió la segunda explicación ("No entendí").
    pub simple: bool,
    /// Pantalla a la que se regresa.
    pub back: Screen,
    /// Aviso de la voz (por ejemplo, que aún se prepara).
    pub voice_msg: Option<(String, Instant)>,
}

/// Qué foto se toma al terminar de enfocar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Single,
    Burst(usize),
    Bracket(u8),
    Stack,
    FocusStack,
    Hold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfPrep {
    None,
    /// Ya estaba enfocado (continuo): solo bloquear.
    Lock,
    /// Barrido completo de enfoque.
    Scan,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shot {
    Idle,
    Countdown {
        until: Instant,
        total: u8,
    },
    /// Esperando a que el pulso esté quieto para disparar.
    Steady {
        since: Instant,
    },
    /// Enfocando / midiendo el flash antes de disparar.
    /// `trig0`: disparos de enfoque y de flash confirmados antes de pedir los nuestros.
    Prepare {
        since: Instant,
        seq0: u64,
        trig0: (u32, u32),
        af: bool,
        ae: bool,
        plan: Plan,
        unlock: bool,
    },
    Capturing {
        since: Instant,
        remaining: usize,
    },
    Stacking {
        since: Instant,
        done: usize,
        total: usize,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct HoldState {
    pub taken: u32,
    pub inflight: u32,
    unlock: bool,
}

const HOLD_MAX: u32 = 60;
/// Ancho de la imagen chica con la que se mide el movimiento (potencia de 2).
const STAB_W: usize = 256;
const FOCUS_STACK_FRAMES: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct Focus {
    /// Punto tocado, relativo a la vista previa en pantalla (0..1).
    pub uv: (f32, f32),
    /// El mismo punto en coordenadas del sensor.
    pub stream: (f32, f32),
    pub at: Instant,
    pub locked: bool,
    /// Disparos de enfoque confirmados antes de este toque (para no mostrar un estado viejo).
    pub trig0: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProParam {
    Iso,
    Shutter,
    Focus,
    Awb,
    Ev,
    Profile,
    More,
}

/// Balance de blancos elegido en Pro.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wb {
    Auto,
    Preset(u8),
    Kelvin(u32),
}

/// Modo Pro: cada valor en automático (None) o fijo. Si solo uno es fijo, la app calcula el otro
/// (prioridad a la velocidad o al ISO) con su propio medidor de luz.
#[derive(Clone, Copy, Debug)]
pub struct Pro {
    pub iso: Option<i32>,
    pub shutter: Option<i64>,
    pub wb: Wb,
    pub param: ProParam,
    /// Exposición total medida (tiempo en ns × ISO) para la prioridad.
    pub product: f64,
}

/// Una prueba de la autoprueba.
#[derive(Clone, Debug)]
pub struct TestCase {
    pub label: String,
    pub capture: Capture,
    pub scene: Scene,
    pub state: TestState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TestState {
    Pending,
    Running,
    Ok(String),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TestPhase {
    /// Esperando a que la cámara esté lista con la escena de la prueba.
    Prepare { since: Instant },
    /// Ya se disparó; esperando que se guarde.
    Shoot { since: Instant },
    /// Grabando video de prueba.
    Recording { since: Instant },
}

pub struct SelfTest {
    pub cases: Vec<TestCase>,
    pub idx: usize,
    phase: TestPhase,
    saved: usize,
    frames_at_start: u64,
    pub started: Instant,
    restore: Settings,
    error: Option<String>,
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
    CycleStab,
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
    ProIso(Option<i32>),
    ProShutter(Option<i64>),
    ManualFocus(Option<f32>),
    ProWb(Wb),
    ProParam(ProParam),
    SetProfile(Profile),
    HoldBurst(bool),
    StartInterval,
    StopInterval,
    OpenDiagnostics,
    OpenTutorial,
    Help(&'static str),
    CloseTutorial,
    TutSpeak(String),
    TutTry(crate::tutorial::Try),
    WelcomeDone,
    StartSelfTest,
    StopSelfTest,
    ClearLog,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct PipeKey {
    cam: usize,
    preview: (i32, i32),
    still: Still,
    encoder: bool,
    raw: Option<(i32, i32)>,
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
    rawr: Arc<RawReceiver>,
    sinks: Sinks,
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
    /// Enfoque manual (dioptrías; 0 = infinito), en cualquier escena.
    pub mf: Option<f32>,
    /// Última vez que se movió el enfoque manual (muestra contorno y lupa).
    pub mf_at: Option<Instant>,
    pub ev: i32,
    pub pro: Pro,
    /// Intervalómetro: próxima foto y cuántas lleva.
    pub interval: Option<(Instant, u32)>,
    /// Ráfaga mientras se mantiene el obturador.
    pub hold: Option<HoldState>,
    pub hold_ended: Option<Instant>,
    /// Desde cuándo se mantiene presionado el obturador (lo maneja la interfaz).
    pub shutter_down: Option<Instant>,
    pub hold_requested: bool,
    /// Cuándo mostrar la explicación del contorno de enfoque.
    pub legend_at: Option<Instant>,
    /// Desde cuándo la lente está en su punto más cercano sin poder enfocar (demasiado cerca).
    pub too_close_since: Option<Instant>,
    /// Escena que ya se desplazó a la vista en la fila de escenas.
    pub scene_scrolled: Option<Scene>,
    /// Barrido de enfoque antes del disparo (el pedido continuo usa enfoque normal).
    af_scan: bool,
    /// Barra de enfoque manual visible.
    pub mf_panel: bool,
    /// Estabilizador propio (giroscopio) y su última corrección (homografía de la vista).
    /// Estabilizador: medición por imagen, camino suave y el cuadro anterior (instante y orientación).
    pcorr: PhaseCorr,
    path: PathStab,
    stab_prev: Option<(i64, Option<stab::Quat>)>,
    pub stab_h: Option<[f32; 9]>,
    /// El estabilizador propio no se pudo usar en este celular: se usa el de la cámara.
    pub eis_fallback: bool,
    /// Balance propio bajo el agua (ganancias R, G, G, B).
    uw_gains: Option<[f32; 4]>,
    /// Archivos guardados durante la autoprueba (para borrarlos al final).
    test_media: Vec<GlobalRef>,
    pub selftest: Option<SelfTest>,
    pub last_test: Vec<TestCase>,
    pub tut: Tut,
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
        let rawr = Arc::new(RawReceiver::new(saver.clone()));
        let stackw = StackWorker::spawn(bus.clone(), saver.clone());
        let sinks = Sinks { jpeg: jpeg.clone(), yuv: stackw.sink.clone(), raw: rawr.clone() };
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
            rawr,
            sinks,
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
            mf: None,
            mf_at: None,
            ev: 0,
            pro: Pro { iso: None, shutter: None, wb: Wb::Auto, param: ProParam::Iso, product: 0.0 },
            interval: None,
            hold: None,
            hold_ended: None,
            shutter_down: None,
            hold_requested: false,
            legend_at: Some(Instant::now()),
            scene_scrolled: None,
            too_close_since: None,
            af_scan: false,
            mf_panel: false,
            pcorr: PhaseCorr::new(STAB_W, 128),
            path: PathStab::default(),
            stab_prev: None,
            stab_h: None,
            eis_fallback: false,
            uw_gains: None,
            test_media: Vec::new(),
            selftest: None,
            last_test: Vec::new(),
            tut: Tut { idx: 0, index: true, steps: 1, simple: false, back: Screen::Camera, voice_msg: None },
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

    /// ¿Esta foto se procesa juntando tomas YUV? (escenas de apilado o Auto con HDR)
    pub fn stack_photo(&self) -> bool {
        self.settings.capture == Capture::Photo
            && (self.settings.scene.uses_stacking()
                || (self.settings.scene == Scene::Auto && self.settings.hdr_auto))
    }

    /// ¿Se guardará RAW con esta escena y cámara?
    pub fn raw_active(&self, info: &CamInfo) -> bool {
        self.settings.raw && !self.stack_photo() && info.raw_size().is_some()
    }

    pub fn photo_aspect(&self) -> f32 {
        self.settings.photo_aspect.ratio()
    }

    fn desired_pipe(&self, info: &CamInfo, cam: usize) -> PipeKey {
        match self.settings.capture {
            Capture::Photo => {
                let a = self.photo_aspect();
                let (pw, ph) = if a > 1.5 { (1920, 1080) } else { (1440, 1080) };
                let preview = info
                    .pick_size(camera::FMT_PRIVATE, a, pw, ph, pw as i64 * ph as i64)
                    .unwrap_or((1280, 960));
                let still = if self.stack_photo() {
                    info.pick_size(camera::FMT_YUV, a, 8192, 8192, 12_600_000)
                        .map(|(w, h)| Still::Yuv(w, h))
                        .unwrap_or(Still::None)
                } else {
                    let area = match self.settings.photo_res {
                        PhotoRes::Standard => 12_600_000,
                        PhotoRes::Max => 50_400_000,
                    };
                    info.pick_size(camera::FMT_JPEG, a, 16384, 16384, area)
                        .map(|(w, h)| Still::Jpeg(w, h))
                        .unwrap_or(Still::None)
                };
                let raw = if self.raw_active(info) { info.raw_size() } else { None };
                PipeKey { cam, preview, still, encoder: false, raw }
            }
            Capture::Video if self.eis_active(info) => {
                // Estabilizador propio: la cámara entrega cuadros a la GPU, que los corrige y los manda
                // a la pantalla y al codificador. Si se puede, en 4K para grabar 1080p: el sobrante
                // sirve de margen para corregir (y de zoom sin perder detalle).
                let rec = self.record_size(info);
                let fps = self.record_fps(info);
                let big = (3840, 2160);
                let preview = if rec.0 < big.0
                    && info.sizes(camera::FMT_PRIVATE).contains(&big)
                    && info.supports_fps(big.0, big.1, fps)
                {
                    big
                } else {
                    rec
                };
                PipeKey { cam, preview, still: Still::None, encoder: false, raw: None }
            }
            Capture::Video => {
                let preview = info
                    .pick_size(camera::FMT_PRIVATE, 16.0 / 9.0, 1920, 1080, 1920 * 1080)
                    .unwrap_or((1280, 720));
                PipeKey { cam, preview, still: Still::None, encoder: self.rec.is_some(), raw: None }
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
                let hidden = cam.cams.get(idx).map(|c| c.hidden).unwrap_or(false);
                if let Err(e) = cam.open(idx) {
                    log::error!("Abrir cámara {idx}: {e}");
                    if self.selected_cam.is_some() {
                        // Lente extra que el sistema no deja usar: volver a la principal.
                        self.selected_cam = None;
                        self.toast(if hidden {
                            "Tu celular no deja que otras apps usen esa lente; se usa la principal."
                        } else {
                            "No se pudo abrir esa lente; se usa la principal."
                        });
                        return;
                    }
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
            let cfg = PipelineCfg { preview: key.preview, still: key.still, encoder, raw: key.raw };
            let sinks = self.sinks.clone();
            let cam = self.cam.as_mut().expect("cámara");
            match cam.configure(&cfg, &sinks) {
                Ok(y) => {
                    self.yuv = y;
                    self.configured = Some(key);
                    self.reset_stab();
                    self.stab_h = None;
                    self.applied = None;
                    self.cam_status = None;
                    self.preview = None;
                    log::info!("Sesión: {key:?}");
                }
                Err(e) => {
                    log::error!("Configurar {key:?}: {e}");
                    if key.raw.is_some() {
                        self.settings.raw = false;
                        self.toast("Tu cámara no acepta RAW junto con JPEG; se apagó RAW.");
                        return;
                    }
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

    /// Balance de blancos de una temperatura (o el modo de cámara más parecido si no se puede).
    fn kelvin_wb(info: &CamInfo, k: u32) -> Result<([f32; 4], camera::RatMat), u8> {
        if info.manual_color()
            && let Some((g, t)) = info.sensor_color().white_balance(k as f32)
        {
            return Ok((g, camera::f32_ratmat(&t)));
        }
        Err(match k {
            0..=3500 => val::AWB_MODE_INCANDESCENT,
            3501..=4600 => val::AWB_MODE_FLUORESCENT,
            4601..=6000 => val::AWB_MODE_DAYLIGHT,
            6001..=7000 => val::AWB_MODE_CLOUDY_DAYLIGHT,
            _ => val::AWB_MODE_SHADE,
        })
    }

    /// Tiempo más largo que la app elige sola en Pro (con ISO fijo): más lento congela la vista.
    fn pro_max_auto_t(&self, info: &CamInfo) -> i64 {
        let cap = if self.settings.capture == Capture::Video {
            1_000_000_000 / self.record_fps(info).max(1) as i64
        } else {
            250_000_000
        };
        cap.min(info.exposure.1).max(info.exposure.0)
    }

    /// Exposición del modo Pro: (tiempo, ISO) o None si todo es automático.
    pub fn pro_exposure(&self, info: &CamInfo) -> Option<(i64, i32)> {
        let video = self.settings.capture == Capture::Video;
        let max_t = if video {
            1_000_000_000 / self.record_fps(info).max(1) as i64
        } else {
            info.exposure.1.min(4_000_000_000)
        };
        let p = if self.pro.product > 0.0 { self.pro.product } else { 16_666_666.0 * 400.0 };
        match (self.pro.iso, self.pro.shutter) {
            (None, None) => None,
            (Some(i), Some(t)) => Some((t.clamp(info.exposure.0, max_t), i)),
            (Some(i), None) => {
                let t = ((p / i.max(1) as f64) as i64).clamp(info.exposure.0, self.pro_max_auto_t(info));
                Some((t, i))
            }
            (None, Some(t)) => {
                let t = t.clamp(info.exposure.0, max_t);
                Some((t, ((p / t as f64).round() as i32).clamp(info.iso.0, info.iso.1)))
            }
        }
    }

    /// ¿Se puede usar el estabilizador propio con esta cámara? (trasera, con giroscopio y con una
    /// pantalla que permita dibujar en el video)
    pub fn eis_supported(&self, info: &CamInfo) -> bool {
        !info.is_front()
            && self.sensors.motion.has_gyro.load(std::sync::atomic::Ordering::Relaxed)
            && self.gfx.as_ref().map(|g| g.recordable).unwrap_or(false)
            && !self.eis_fallback
    }

    /// Estabilizador propio activo (video, modo Súper o Fijo, y se puede).
    pub fn eis_active(&self, info: &CamInfo) -> bool {
        self.settings.capture == Capture::Video
            && self.settings.stab.gyro()
            && self.settings.video_kind != VideoKind::SlowMo
            && self.eis_supported(info)
    }

    /// Modo de estabilización que se le pide a la cámara.
    fn camera_vstab(&self, info: &CamInfo) -> u8 {
        if self.settings.capture == Capture::Photo {
            return if self.settings.stab_photo_preview { val::VSTAB_PREVIEW } else { val::VSTAB_OFF };
        }
        match self.settings.stab {
            StabMode::Off => val::VSTAB_OFF,
            // Con el propio, la cámara no debe estabilizar (si no, se corrige dos veces).
            _ if self.eis_active(info) => val::VSTAB_OFF,
            _ => val::VSTAB_PREVIEW,
        }
    }

    /// Geometría de la cámara para el cuadro (tamaño, focal en píxeles y ejes).
    fn cam_geom(&self, info: &CamInfo, w: i32, h: i32) -> CamGeom {
        let live = self.live();
        let focal = if live.focal > 0.0 { live.focal } else { info.focal } as f64;
        let pixel_w = if info.pixel_array.0 > 0 { info.pixel_array.0 } else { info.active.2 } as f64;
        let f = stab::focal_px(
            focal,
            info.sensor_mm.0 as f64,
            pixel_w,
            info.active.2 as f64,
            info.active.3 as f64,
            w as f64,
            h as f64,
            self.zoom.max(1.0) as f64,
        );
        CamGeom { w: w as f64, h: h as f64, f, dev_to_cam: stab::back_camera_axes(info.orientation) }
    }

    /// Instante del medio de la exposición de un cuadro, en el reloj del giroscopio (arranque).
    fn frame_mid_time(&self, info: &CamInfo, ts: i64) -> i64 {
        let live = self.live();
        let mut t = ts + live.exposure_ns.max(0) / 2 + live.rs_skew.max(0) / 2;
        if !info.ts_realtime {
            // Reloj monotónico: sumar el tiempo que el celular estuvo dormido.
            let now = |clock| {
                let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
                unsafe { libc::clock_gettime(clock, &mut ts) };
                ts.tv_sec * 1_000_000_000 + ts.tv_nsec
            };
            t += now(libc::CLOCK_BOOTTIME) - now(libc::CLOCK_MONOTONIC);
        }
        t
    }

    /// ¿Estás más cerca de lo que la lente puede enfocar? (la lente se queda en su punto más cercano
    /// y la cámara no logra enfocar).
    fn check_too_close(&mut self) {
        let close = match self.info() {
            Some(i) if i.has_autofocus() && i.min_focus > 0.0 && !i.is_front() && self.mf.is_none() => {
                let live = self.live();
                live.focus_dist >= i.min_focus * 0.9
                    && matches!(
                        live.af_state,
                        val::AF_STATE_PASSIVE_UNFOCUSED
                            | val::AF_STATE_NOT_FOCUSED_LOCKED
                            | val::AF_STATE_PASSIVE_SCAN
                            | val::AF_STATE_ACTIVE_SCAN
                    )
            }
            _ => false,
        };
        if close {
            self.too_close_since.get_or_insert_with(Instant::now);
        } else {
            self.too_close_since = None;
        }
    }

    /// Mensaje de "muy cerca" si lleva un momento así.
    pub fn too_close_msg(&self) -> Option<String> {
        let since = self.too_close_since?;
        if since.elapsed() < Duration::from_millis(700) {
            return None;
        }
        let info = self.info()?;
        let cm = (100.0 / info.min_focus).round().max(1.0);
        let macro_lens = self
            .main_index()
            .and_then(|m| self.cam.as_ref().map(|c| c.lens_options(m).iter().any(|l| l.2 == "Macro")))
            .unwrap_or(false);
        Some(format!(
            "📏 Muy cerca: la cámara enfoca desde unos {cm} cm. Aléjate un poco y usa el zoom (2×, 5×) para verlo grande{}.",
            if macro_lens { ", o toca 🔬" } else { "" }
        ))
    }

    fn reset_stab(&mut self) {
        self.pcorr.reset();
        self.path.reset();
        self.stab_prev = None;
    }

    /// Zoom del estabilizador propio: (zoom que se le pide a la cámara, zoom que hace la GPU).
    /// Con un cuadro más grande que el video (4K para grabar 1080p), parte del zoom se hace en la
    /// GPU y ese sobrante es margen para corregir el temblor sin perder detalle.
    pub fn eis_zoom_split(&self, info: &CamInfo) -> (f32, f32) {
        let z = self.zoom;
        if !self.eis_active(info) || z < 1.0 {
            return (z, 1.0);
        }
        let headroom = match self.configured {
            Some(k) if k.preview.0 > 0 => {
                let (rw, _) = self.record_size(info);
                (k.preview.0 as f32 / rw.max(1) as f32).clamp(1.0, 2.0)
            }
            _ => 1.0,
        };
        let digital = z.min(headroom).max(1.0);
        (z / digital, digital)
    }

    /// Corrección del estabilizador para un cuadro: el desplazamiento sale de la imagen (de cerca
    /// es casi todo moverse de lado, que el giroscopio no ve) y el giro, del giroscopio. Sin
    /// textura en la imagen, el desplazamiento también sale del giroscopio.
    fn stab_matrix(&mut self, info: &CamInfo, buf: &PreviewBuf) -> [f32; 9] {
        let mode =
            if self.settings.stab == StabMode::Locked { vstab::Mode::Locked } else { vstab::Mode::Smooth };
        let (hal_zoom, digital) = self.eis_zoom_split(info);
        let crop = digital as f64 * mode.crop();
        let (w, h) = (buf.w.max(1) as f64, buf.h.max(1) as f64);
        // Imagen chica del cuadro tal cual (sin girar ni recortar) para medir el movimiento.
        let sh = ((STAB_W as f64 * h / w).round() as usize).max(128);
        let raw = PreviewStyle {
            rect: [0.0; 4],
            ms: [1.0, 0.0, 0.0],
            mt: [0.0, 1.0, 0.0],
            mw: [0.0, 0.0, 1.0],
            peaking: false,
            zebra: false,
            peak_color: [0.0; 3],
            noise: 0.0,
        };
        let small = self.gfx.as_mut().and_then(|g| g.read_small(buf, &raw, STAB_W as i32, sh as i32));
        let measured = small.and_then(|px| {
            let luma: Vec<f32> = px
                .chunks_exact(4)
                .map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32)
                .collect();
            self.pcorr.push(&luma, STAB_W, sh)
        });
        // Giroscopio: orientación de este cuadro y movimiento desde el anterior.
        let t = self.frame_mid_time(info, buf.ts);
        let q = self.sensors.motion.gyro.lock().ok().and_then(|log| log.at(t));
        let mut geom = self.cam_geom(info, buf.w, buf.h);
        geom.f *= hal_zoom.max(1.0) as f64 / self.zoom.max(1.0) as f64;
        let (dt, gyro) = match self.stab_prev {
            Some((t0, q0)) if t > t0 => {
                let g = match (q0, q) {
                    (Some(a), Some(b)) => Some(vstab::gyro_motion(&geom, a, b)),
                    _ => None,
                };
                ((t - t0) as f64 * 1e-9, g)
            }
            _ => (0.0, None),
        };
        self.stab_prev = Some((t, q));
        let scale = w / STAB_W as f64;
        let motion = match (measured, gyro) {
            (Some((dx, dy, conf)), g) if conf >= 0.12 => {
                Motion { dx: dx * scale, dy: dy * scale, rot: g.map(|g| g.rot).unwrap_or(0.0) }
            }
            (_, Some(g)) => g,
            _ => Motion::default(),
        };
        self.path.update_crop(motion, dt, w, h, mode, crop)
    }

    /// Ajustes de la cámara según escena, toques y ajustes del usuario.
    pub fn controls(&self, info: &CamInfo, purpose: Purpose) -> Controls {
        let s = &self.settings;
        let video = s.capture == Capture::Video;
        let mut c = Controls {
            preview_aspect: if video { 16.0 / 9.0 } else { self.photo_aspect() },
            zoom: self.eis_zoom_split(info).0,
            ev: self.ev,
            vstab: self.camera_vstab(info),
            ois: !self.eis_active(info),
            jpeg_quality: s.jpeg_quality,
            video,
            profile: s.profile,
            af_macro: matches!(s.scene, Scene::Insects | Scene::Macro),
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
            Scene::Auto | Scene::Insects | Scene::Macro => {}
            Scene::Plants => {
                // En video no hay revelado propio: perfil vivo para que los verdes resalten.
                if video && s.profile == Profile::Normal {
                    c.profile = Profile::Vivid;
                }
            }
            Scene::Underwater => {
                // Balance propio (gris promedio, ver `analyze`); sin control de color, el modo más cálido.
                match (info.manual_color(), self.uw_gains, self.live().cc_transform) {
                    (true, Some(g), Some(t)) => c.wb_manual = Some((g, t)),
                    // Primero balance automático: de ahí salen las ganancias para empezar.
                    (true, _, _) => c.awb = val::AWB_MODE_AUTO,
                    _ => {
                        c.awb = if info.awb_modes.contains(&val::AWB_MODE_SHADE) {
                            val::AWB_MODE_SHADE
                        } else {
                            val::AWB_MODE_CLOUDY_DAYLIGHT
                        }
                    }
                }
            }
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
                c.manual = self.pro_exposure(info);
                match self.pro.wb {
                    Wb::Auto => {}
                    Wb::Preset(m) => c.awb = m,
                    Wb::Kelvin(k) => match Self::kelvin_wb(info, k) {
                        Ok(m) => c.wb_manual = Some(m),
                        Err(mode) => c.awb = mode,
                    },
                }
            }
        }
        if self.af_scan && !matches!(c.af, Af::Manual(_)) {
            c.af = Af::Single;
        }
        // El enfoque manual manda sobre el automático en cualquier escena.
        if let Some(d) = self.mf
            && info.can_manual_focus()
        {
            c.af = Af::Manual(d);
        }
        if purpose == Purpose::Still {
            c.high_quality = true;
            c.raw = self.raw_active(info);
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
        if self.interval.is_some() {
            self.interval = None;
            self.toast("Intervalómetro detenido");
            return;
        }
        match self.shot {
            Shot::Countdown { .. } => {
                self.shot = Shot::Idle; // tocar otra vez cancela
                return;
            }
            Shot::Steady { .. } => {
                // Tocar otra vez mientras espera: disparar ya.
                self.shot = Shot::Idle;
                self.take_photo();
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
        // Disparo estable: si la mano se mueve, esperar un instante a que se quede quieta.
        if self.settings.steady_shot
            && self.settings.scene != Scene::Insects
            && self.sensors.motion.has_gyro.load(std::sync::atomic::Ordering::Relaxed)
            && !self.sensors.motion.hand_steady()
        {
            self.shot = Shot::Steady { since: Instant::now() };
            return;
        }
        self.take_photo();
    }

    /// Qué tipo de foto toca con la escena y los ajustes actuales.
    fn plan(&self, info: &CamInfo) -> Plan {
        let s = &self.settings;
        if s.scene.can_focus_stack() && s.focus_stack && info.can_manual_focus() && self.yuv_ok(info) {
            return Plan::FocusStack;
        }
        if self.stack_photo() {
            return Plan::Stack;
        }
        if s.scene == Scene::Pro && s.bracket >= 3 {
            return Plan::Bracket(s.bracket);
        }
        if s.scene == Scene::Insects && s.burst_count > 1 {
            return Plan::Burst(s.burst_count as usize);
        }
        Plan::Single
    }

    fn yuv_ok(&self, info: &CamInfo) -> bool {
        !info.sizes(camera::FMT_YUV).is_empty()
    }

    fn take_photo(&mut self) {
        if self.settings.capture != Capture::Photo {
            return;
        }
        let Some(info) = self.info().cloned() else { return };
        let plan = self.plan(&info);
        self.begin_shot(&info, plan);
    }

    /// Antes de disparar: enfocar (y medir el flash) y esperar a que la cámara confirme.
    fn begin_shot(&mut self, info: &CamInfo, plan: Plan) {
        if matches!(plan, Plan::Stack | Plan::FocusStack) && self.yuv.is_none() {
            self.toast("La cámara aún se está preparando.");
            return;
        }
        let live = self.live();
        let ctl = self.controls(info, Purpose::Preview);
        let flash = matches!(plan, Plan::Single | Plan::Burst(_))
            && matches!(self.settings.flash, Flash::Auto | Flash::On)
            && info.flash
            && ctl.manual.is_none();
        // Enfoque: si ya está enfocado, solo se bloquea; si no, se hace un barrido completo.
        let mut af = AfPrep::None;
        if info.has_autofocus() {
            match ctl.af {
                Af::Continuous => {
                    af =
                        if matches!(live.af_state, val::AF_STATE_PASSIVE_FOCUSED | val::AF_STATE_PASSIVE_SCAN)
                        {
                            AfPrep::Lock
                        } else {
                            AfPrep::Scan
                        }
                }
                Af::Single => {
                    if live.af_state != val::AF_STATE_FOCUSED_LOCKED {
                        af = AfPrep::Scan;
                    }
                }
                Af::Manual(_) => {}
            }
        }
        if af == AfPrep::None && !flash {
            self.fire(info, plan, false);
            return;
        }
        if af == AfPrep::Scan {
            // El pedido continuo pasa a enfoque normal (si siguiera en continuo, cancelaría el barrido).
            self.af_scan = true;
            self.update_repeating(true);
        }
        let mut cancel = self.controls(info, Purpose::Preview);
        cancel.af_trigger = val::AF_TRIGGER_CANCEL;
        let mut c = cancel.clone();
        c.af_trigger = if af != AfPrep::None { val::AF_TRIGGER_START } else { val::AF_TRIGGER_IDLE };
        if flash {
            c.ae_trigger = val::AE_PRECAPTURE_START;
        }
        let mut reqs = Vec::new();
        if af == AfPrep::Scan {
            reqs.push((cancel, Purpose::Preview));
        }
        reqs.push((c, Purpose::Preview));
        if let Some(cam) = self.cam.as_mut()
            && let Err(e) = cam.capture(&reqs)
        {
            self.af_scan = false;
            self.toast(e);
            return;
        }
        self.shot = Shot::Prepare {
            since: Instant::now(),
            seq0: live.seq,
            trig0: (live.af_triggers, live.ae_triggers),
            af: af != AfPrep::None,
            ae: flash,
            plan,
            unlock: af == AfPrep::Lock,
        };
    }

    /// Dispara de verdad (ya enfocado).
    fn fire(&mut self, info: &CamInfo, plan: Plan, unlock: bool) {
        match plan {
            Plan::Single => self.fire_jpeg(info, 1),
            Plan::Burst(n) => self.fire_jpeg(info, n),
            Plan::Bracket(n) => self.fire_bracket(info, n),
            Plan::Stack => self.start_stack(info),
            Plan::FocusStack => self.start_focus_stack(info),
            Plan::Hold => {
                self.hold = Some(HoldState { taken: 0, inflight: 0, unlock });
                self.shot = Shot::Capturing { since: Instant::now(), remaining: 0 };
                self.hold_step(info);
                return; // el enfoque queda fijo mientras dure la ráfaga
            }
        }
        self.release_af(info, unlock);
    }

    /// Después del disparo: el enfoque vuelve a ser continuo.
    fn release_af(&mut self, info: &CamInfo, unlock: bool) {
        self.af_scan = false;
        if unlock {
            let mut cancel = self.controls(info, Purpose::Preview);
            cancel.af_trigger = val::AF_TRIGGER_CANCEL;
            if let Some(cam) = self.cam.as_mut() {
                let _ = cam.capture(&[(cancel, Purpose::Preview)]);
            }
        }
    }

    fn still_controls(&self, info: &CamInfo) -> Controls {
        let mut c = self.controls(info, Purpose::Still);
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
        c
    }

    fn exif_for(&self, info: &CamInfo, st: &Stamp, exposure: Option<i64>, iso: Option<i32>) -> ExifInfo {
        let (make, model) = self.device_names.clone();
        ExifInfo {
            make,
            model,
            software: format!("Lente {}", crate::version::CURRENT),
            datetime: st.exif(),
            orientation_deg: camera::jpeg_orientation(
                info.orientation,
                self.device_orientation(),
                info.is_front(),
            ),
            exposure_ns: exposure,
            iso,
            f_number: Some(info.aperture),
            focal_mm: Some(info.focal),
        }
    }

    /// Datos de color y del sensor para el DNG.
    fn dng_info(&self, info: &CamInfo, st: &Stamp, c: &Controls) -> DngInfo {
        let live = self.live();
        let (make, model) = self.device_names.clone();
        let black = live.dyn_black.unwrap_or(info.black_pattern.map(|v| v as f32));
        let white = if live.dyn_white > 0 { live.dyn_white } else { info.white_level.max(1023) } as u32;
        let raw = info.raw_size().unwrap_or((0, 0));
        let (px, py, pw, ph) = info.precorr;
        let active_area = (raw == info.pixel_array && (pw, ph) != raw && pw > 0 && ph > 0)
            .then(|| [py as u32, px as u32, (py + ph) as u32, (px + pw) as u32]);
        DngInfo {
            make,
            model,
            software: format!("Lente {}", crate::version::CURRENT),
            datetime: st.exif(),
            orientation_deg: c.jpeg_orientation,
            cfa: info.cfa,
            black,
            white,
            color1: info.color1,
            color2: info.color2,
            forward1: info.forward1,
            forward2: info.forward2,
            calib1: info.calib1,
            calib2: info.calib2,
            illum1: info.illum1,
            illum2: info.illum2,
            neutral: live.neutral,
            noise_profile: live.noise[..live.noise_len as usize].to_vec(),
            exposure_ns: c.manual.map(|m| m.0).unwrap_or(live.exposure_ns),
            iso: c.manual.map(|m| m.1).unwrap_or(live.iso),
            f_number: if live.aperture > 0.0 { live.aperture } else { info.aperture },
            focal_mm: if live.focal > 0.0 { live.focal } else { info.focal },
            active_area,
        }
    }

    fn fire_jpeg(&mut self, info: &CamInfo, count: usize) {
        if !self.cam.as_ref().map(|c| c.has_still_output()).unwrap_or(false) {
            self.toast("Esta cámara no permite fotos en este modo.");
            self.shot = Shot::Idle;
            return;
        }
        let mut c = self.still_controls(info);
        let st = Stamp::now();
        if count == 1 {
            let stem = format!("IMG_{}_{:03}", st.file_part(), st.millis);
            self.jpeg.expect_named(vec![format!("{stem}.jpg")]);
            if c.raw {
                let d = self.dng_info(info, &st, &c);
                self.rawr.expect(vec![(format!("{stem}.dng"), st.epoch_ms, d)]);
            }
        } else {
            c.raw = false; // RAW solo en fotos sueltas (cada uno pesa decenas de MB)
            self.jpeg.expect(count);
        }
        let reqs: Vec<(Controls, Purpose)> = (0..count).map(|_| (c.clone(), Purpose::Still)).collect();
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
    }

    /// Horquillado de exposición (AEB): varias fotos de -2 a +2 EV.
    fn fire_bracket(&mut self, info: &CamInfo, n: u8) {
        if !self.cam.as_ref().map(|c| c.has_still_output()).unwrap_or(false) {
            self.shot = Shot::Idle;
            return;
        }
        let evs: &[i32] = if n >= 5 { &[-2, -1, 0, 1, 2] } else { &[-1, 0, 1] };
        let mut base = self.still_controls(info);
        base.raw = false;
        let live = self.live();
        let st = Stamp::now();
        let stem = format!("IMG_{}", st.file_part());
        let mut reqs = Vec::new();
        let mut names = Vec::new();
        for ev in evs {
            let mut c = base.clone();
            if info.manual_sensor() {
                let (t0, iso0) =
                    base.manual.unwrap_or((live.exposure_ns.max(info.exposure.0), live.iso.max(info.iso.0)));
                let mut t = t0 as f64 * 2f64.powi(*ev);
                let mut iso = iso0 as f64;
                let tmax = (info.exposure.1 as f64).min(250_000_000.0);
                if t > tmax {
                    iso *= t / tmax;
                    t = tmax;
                }
                if t < info.exposure.0 as f64 {
                    iso *= t / info.exposure.0 as f64;
                    t = info.exposure.0 as f64;
                }
                c.manual = Some((t as i64, (iso.round() as i32).clamp(info.iso.0, info.iso.1)));
                reqs.push((c.clone(), Purpose::Preview));
            } else {
                c.ev = (base.ev + Self::ev_steps(info, *ev as f32)).clamp(info.ae_comp.0, info.ae_comp.1);
                c.ae_lock = false;
                for _ in 0..8 {
                    reqs.push((c.clone(), Purpose::Preview));
                }
            }
            reqs.push((c, Purpose::Still));
            names.push(format!("{stem}_EV{}{}.jpg", if *ev > 0 { "+" } else { "" }, ev));
        }
        self.jpeg.expect_named(names);
        match self.cam.as_mut().map(|cam| cam.capture(&reqs)) {
            Some(Ok(())) => {
                self.feedback();
                self.shot = Shot::Capturing { since: Instant::now(), remaining: evs.len() };
            }
            Some(Err(e)) => {
                self.toast(e);
                self.shot = Shot::Idle;
            }
            None => self.shot = Shot::Idle,
        }
    }

    /// Ráfaga mientras se mantiene el obturador: siempre 2 fotos en camino.
    fn hold_step(&mut self, info: &CamInfo) {
        let Some(mut h) = self.hold else { return };
        let mut shot_now = false;
        let mut failed = false;
        while h.inflight < 2 && h.taken < HOLD_MAX {
            let mut c = self.still_controls(info);
            c.raw = false;
            let st = Stamp::now();
            self.jpeg.push_named(format!("IMG_{}_RAFAGA{:03}.jpg", st.file_part(), h.taken + 1));
            if let Some(Err(e)) = self.cam.as_mut().map(|cam| cam.capture(&[(c, Purpose::Still)])) {
                self.toast(e);
                failed = true;
                break;
            }
            h.taken += 1;
            h.inflight += 1;
            shot_now = true;
            if self.settings.haptics {
                android::vibrate_click();
            }
            if self.settings.shutter_sound && h.taken.is_multiple_of(3) {
                android::sound_play(android::Sound::Shutter);
            }
        }
        if shot_now {
            // Sin destello blanco en cada foto (sería un parpadeo): el contador lo muestra.
            self.want_thumb = true;
        }
        self.shot = Shot::Capturing { since: Instant::now(), remaining: h.inflight as usize };
        self.hold = Some(h);
        if failed || h.taken >= HOLD_MAX {
            self.end_hold();
        }
    }

    fn end_hold(&mut self) {
        let Some(h) = self.hold.take() else { return };
        self.hold_ended = Some(Instant::now());
        if let Some(info) = self.info().cloned() {
            self.release_af(&info, h.unlock);
        }
        self.shot = if h.inflight == 0 {
            Shot::Idle
        } else {
            Shot::Capturing { since: Instant::now(), remaining: h.inflight as usize }
        };
        if h.taken > 1 {
            self.toast(format!("Ráfaga: {} fotos", h.taken));
        }
    }

    /// Exposición fija para juntar tomas: misma luz total, tiempo limitado por la escena.
    fn stack_exposure(&self, info: &CamInfo, scene: Scene, steady: bool) -> (Option<(i64, i32)>, i32) {
        let live = self.live();
        let t_ae = live.exposure_ns.max(1_000_000);
        let iso_ae = live.iso.max(info.iso.0);
        if !info.manual_sensor() {
            let ev = match scene {
                Scene::Sunset | Scene::Auto => -1.0,
                Scene::Plants => -0.3,
                _ => 0.0,
            };
            return (None, self.ev + Self::ev_steps(info, ev));
        }
        let product = (t_ae as f64) * (iso_ae as f64);
        let (product, t_max) = match scene {
            Scene::Night => (product * 1.4, if steady { 500_000_000 } else { 125_000_000 }),
            Scene::Sunset | Scene::Auto => (product * 0.5, 33_000_000),
            Scene::Macro | Scene::Underwater => (product, 8_000_000),
            Scene::Plants => (product * 0.8, 10_000_000),
            _ => (product, 33_000_000),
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
        if iso > info.iso.1 as f64 {
            // Sin más ISO: alargar el tiempo (hasta lo que pedía la cámara).
            iso = info.iso.1 as f64;
            t = (product / iso).min(t_ae as f64 * 1.4).max(t);
        }
        if iso < info.iso.0 as f64 {
            iso = info.iso.0 as f64;
            t = (product / iso).max(info.exposure.0 as f64);
        }
        (Some((t as i64, (iso.round() as i32).clamp(info.iso.0, info.iso.1))), self.ev)
    }

    fn start_stack(&mut self, info: &CamInfo) {
        let Some(reader) = self.yuv.clone() else {
            self.toast("La cámara aún se está preparando.");
            self.shot = Shot::Idle;
            return;
        };
        let live = self.live();
        let scene = self.settings.scene;
        let steady = self.sensors.motion.is_steady();
        let (frames, recipe, suffix) = match scene {
            Scene::Night => (if steady { 12 } else { 8 }, Recipe::Night, "NOCHE"),
            Scene::Sunset => (6, Recipe::Sunset, "ATARDECER"),
            Scene::Moon => (10, Recipe::Moon, "LUNA"),
            Scene::Macro => (4, Recipe::Macro, "MACRO"),
            Scene::Plants => (5, Recipe::Plants, "PLANTAS"),
            Scene::Underwater => (4, Recipe::Underwater, "ACUATICO"),
            _ => (5, Recipe::Hdr, "HDR"),
        };
        let mut c = self.controls(info, Purpose::Still);
        c.raw = false;
        c.high_quality = false;
        c.minimal_nr = scene == Scene::Moon;
        if scene != Scene::Moon && c.manual.is_none() {
            let (manual, ev) = self.stack_exposure(info, scene, steady);
            match manual {
                Some(m) => c.manual = Some(m),
                None => {
                    c.ae_lock = true;
                    c.ev = ev.clamp(info.ae_comp.0, info.ae_comp.1);
                }
            }
        }
        // Enfoque fijo durante la ráfaga para que todas las tomas coincidan.
        if info.can_manual_focus() && matches!(c.af, Af::Continuous | Af::Single) && live.focus_dist > 0.0 {
            c.af = Af::Manual(live.focus_dist);
        }
        let exposure = c.manual.map(|m| m.0).unwrap_or(live.exposure_ns.max(1_000_000));
        let st = Stamp::now();
        let exif = self.exif_for(info, &st, Some(exposure), c.manual.map(|m| m.1).or(Some(live.iso)));
        let per_frame = Duration::from_nanos(exposure.max(33_000_000) as u64) + Duration::from_millis(250);
        let job = StackJob {
            mode: StackMode::Merge,
            frames,
            recipe,
            exif,
            name: format!("IMG_{}_{}.jpg", st.file_part(), suffix),
            date_ms: st.epoch_ms,
            quality: self.settings.jpeg_quality,
            reader,
            timeout: per_frame * frames as u32 + Duration::from_secs(4),
        };
        let mut reqs: Vec<(Controls, Purpose)> = Vec::new();
        if c.manual.is_some() || matches!(c.af, Af::Manual(_)) {
            // Un cuadro de vista previa con los valores nuevos para que el sensor y la lente se acomoden.
            reqs.push((c.clone(), Purpose::Preview));
        }
        reqs.extend((0..frames).map(|_| (c.clone(), Purpose::Still)));
        self.stackw.submit(job);
        if let Some(Err(e)) = self.cam.as_mut().map(|cam| cam.capture(&reqs)) {
            self.toast(e);
        }
        self.feedback();
        self.shot = Shot::Stacking { since: Instant::now(), done: 0, total: frames };
    }

    /// Apilado de enfoque: varias tomas de cerca a lejos y se queda con lo nítido de cada una.
    fn start_focus_stack(&mut self, info: &CamInfo) {
        let Some(reader) = self.yuv.clone() else {
            self.toast("La cámara aún se está preparando.");
            self.shot = Shot::Idle;
            return;
        };
        let live = self.live();
        let scene = self.settings.scene;
        let d0 = self.mf.unwrap_or(live.focus_dist);
        let d0 = if d0 > 0.05 { d0 } else { info.min_focus * 0.5 };
        let near = (d0 * 1.45).min(info.min_focus);
        let far = (d0 * 0.6).max(0.0);
        let n = FOCUS_STACK_FRAMES;
        let mut c = self.controls(info, Purpose::Still);
        c.raw = false;
        c.high_quality = false;
        if c.manual.is_none() {
            let (manual, ev) = self.stack_exposure(info, Scene::Macro, false);
            match manual {
                Some(m) => c.manual = Some(m),
                None => {
                    c.ae_lock = true;
                    c.ev = ev;
                }
            }
        }
        let mut reqs = Vec::new();
        for i in 0..n {
            let d = near + (far - near) * i as f32 / (n - 1) as f32;
            let mut ci = c.clone();
            ci.af = Af::Manual(d);
            // Dos cuadros de vista previa para que la lente llegue a la distancia antes de la toma.
            reqs.push((ci.clone(), Purpose::Preview));
            reqs.push((ci.clone(), Purpose::Preview));
            reqs.push((ci, Purpose::Still));
        }
        let exposure = c.manual.map(|m| m.0).unwrap_or(live.exposure_ns.max(1_000_000));
        let st = Stamp::now();
        let exif = self.exif_for(info, &st, Some(exposure), c.manual.map(|m| m.1).or(Some(live.iso)));
        let recipe = if scene == Scene::Plants { Recipe::Plants } else { Recipe::Macro };
        let per_frame =
            Duration::from_nanos(exposure.max(33_000_000) as u64 * 3) + Duration::from_millis(250);
        let job = StackJob {
            mode: StackMode::Focus,
            frames: n,
            recipe,
            exif,
            name: format!("IMG_{}_ENFOQUE.jpg", st.file_part()),
            date_ms: st.epoch_ms,
            quality: self.settings.jpeg_quality,
            reader,
            timeout: per_frame * n as u32 + Duration::from_secs(4),
        };
        self.stackw.submit(job);
        if let Some(Err(e)) = self.cam.as_mut().map(|cam| cam.capture(&reqs)) {
            self.toast(e);
        }
        self.feedback();
        self.shot = Shot::Stacking { since: Instant::now(), done: 0, total: n };
    }

    fn update_shot(&mut self) {
        let now = Instant::now();
        match self.shot {
            Shot::Countdown { until, .. } if now >= until => {
                self.shot = Shot::Idle;
                self.take_photo();
            }
            Shot::Steady { since }
                if self.sensors.motion.hand_steady() || since.elapsed() > Duration::from_millis(1200) =>
            {
                self.shot = Shot::Idle;
                self.take_photo();
            }
            Shot::Prepare { since, seq0, trig0, af, ae, plan, unlock } => {
                let live = self.live();
                // Los resultados que llegan justo después todavía son de pedidos anteriores: solo
                // cuentan los que vienen después de que la cámara confirmó nuestro disparo (o, si el
                // celular no lo informa, tras varios cuadros).
                let late = live.seq >= seq0 + 8;
                let af_done = !af
                    || ((live.af_triggers != trig0.0 || late)
                        && matches!(
                            live.af_state,
                            val::AF_STATE_FOCUSED_LOCKED | val::AF_STATE_NOT_FOCUSED_LOCKED
                        ));
                let ae_done = !ae
                    || ((live.ae_triggers != trig0.1 || late)
                        && matches!(
                            live.ae_state,
                            val::AE_STATE_CONVERGED | val::AE_STATE_FLASH_REQUIRED | val::AE_STATE_LOCKED
                        ));
                let fresh = live.seq >= seq0 + 2;
                let limit = match self.settings.scene {
                    Scene::Insects => Duration::from_millis(900),
                    _ if ae => Duration::from_millis(1800),
                    _ => Duration::from_millis(1500),
                };
                let waited = since.elapsed();
                if (fresh && af_done && ae_done && waited > Duration::from_millis(60)) || waited > limit {
                    if af && live.af_state != val::AF_STATE_FOCUSED_LOCKED {
                        if self.settings.scene.close_up() {
                            self.toast("No se logró enfocar: aléjate un poco o usa la barra ⌖.");
                        } else {
                            log::info!("Disparo sin confirmar enfoque (estado {})", live.af_state);
                        }
                    }
                    if let Some(info) = self.info().cloned() {
                        self.fire(&info, plan, unlock);
                    } else {
                        self.shot = Shot::Idle;
                        self.af_scan = false;
                    }
                }
            }
            Shot::Capturing { since, .. }
                if since.elapsed() > Duration::from_secs(8) && self.hold.is_none() =>
            {
                self.shot = Shot::Idle
            }
            Shot::Stacking { since, .. }
                if !self.stackw.is_busy() && since.elapsed() > Duration::from_secs(1) =>
            {
                self.shot = Shot::Idle
            }
            _ => {}
        }
        // El enfoque por toque vuelve a automático tras unos segundos (salvo si está bloqueado o
        // si es una escena de cerca, donde moverlo solo estorba).
        if let Some(f) = self.focus
            && !f.locked
            && f.at.elapsed() > Duration::from_secs(if self.settings.scene.close_up() { 60 } else { 8 })
            && matches!(self.shot, Shot::Idle)
            && !self.is_recording()
        {
            self.focus = None;
        }
        // Intervalómetro.
        if let Some((next, done)) = self.interval
            && now >= next
            && matches!(self.shot, Shot::Idle)
            && !self.stackw.is_busy()
        {
            let total = self.settings.interval_count.max(1) as u32;
            self.take_photo();
            let done = done + 1;
            self.interval = if done >= total {
                self.toast(format!("Intervalómetro: {done} fotos listas"));
                None
            } else {
                Some((now + Duration::from_secs(self.settings.interval_s.max(1) as u64), done))
            };
        }
    }

    /// Toque en la vista previa: enfocar (y medir) en ese punto.
    fn focus_at(&mut self, u: f32, v: f32, locked: bool) {
        let Some(info) = self.info().cloned() else { return };
        if self.hold.is_some() || matches!(self.shot, Shot::Prepare { .. } | Shot::Stacking { .. }) {
            return;
        }
        let mut stream = camera::screen_to_stream(u, v, info.orientation, info.is_front());
        // Con el estabilizador propio, la pantalla muestra un recorte corregido del cuadro.
        if let Some(h) = self.stab_h {
            let p = [
                h[0] * stream.0 + h[1] * stream.1 + h[2],
                h[3] * stream.0 + h[4] * stream.1 + h[5],
                h[6] * stream.0 + h[7] * stream.1 + h[8],
            ];
            if p[2].abs() > 1e-6 {
                stream = ((p[0] / p[2]).clamp(0.0, 1.0), (p[1] / p[2]).clamp(0.0, 1.0));
            }
        }
        let trig0 = self.live().af_triggers;
        self.focus = Some(Focus { uv: (u, v), stream, at: Instant::now(), locked, trig0 });
        if self.mf.take().is_some() {
            self.toast("Enfoque automático");
        }
        // Primero el pedido continuo en modo de enfoque por toque; luego cancelar el barrido
        // anterior y empezar uno nuevo en este punto (si no, el modo continuo lo cancela).
        self.update_repeating(true);
        if info.has_autofocus() {
            let mut cancel = self.controls(&info, Purpose::Preview);
            cancel.af_trigger = val::AF_TRIGGER_CANCEL;
            let mut start = cancel.clone();
            start.af_trigger = val::AF_TRIGGER_START;
            if let Some(cam) = self.cam.as_mut()
                && let Err(e) = cam.capture(&[(cancel, Purpose::Preview), (start, Purpose::Preview)])
            {
                log::warn!("Enfoque por toque: {e}");
            }
        }
        if locked {
            self.toast("Enfoque y exposición bloqueados");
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
            quality: self.settings.video_quality,
        };
        let eis = self.eis_active(&info);
        match Recorder::start(cfg, self.bus.clone()) {
            Ok(r) => {
                if eis {
                    // Estabilizador propio: la GPU dibuja cada cuadro corregido en el codificador.
                    let attached = match self.gfx.as_mut() {
                        Some(g) => g.attach_encoder(r.window() as *mut std::ffi::c_void),
                        None => Err("sin pantalla".into()),
                    };
                    if let Err(e) = attached {
                        log::error!("Estabilizador propio: {e}");
                        self.eis_fallback = true;
                        self.toast(
                            "Tu celular no deja usar el estabilizador propio; se usa el de la cámara.",
                        );
                    }
                }
                self.rec = Some(r);
                self.rec_finishing = false;
                self.reset_stab();
                if !self.eis_active(&info) {
                    self.configured = None; // la sesión necesita la superficie del codificador
                }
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
        // La GPU deja de dibujar en el codificador antes de cerrarlo.
        if let Some(g) = self.gfx.as_mut() {
            g.detach_encoder();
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
        // Promedio de color de los tonos medios (para el balance bajo el agua).
        let (mut mr, mut mg, mut mb, mut mn) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let (mut top, mut bottom) = (0.0f32, 0.0f32);
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                let (r, g, b) = (px[o] as f32, px[o + 1] as f32, px[o + 2] as f32);
                let l = 0.299 * r + 0.587 * g + 0.114 * b;
                lumas.push(l);
                if (20.0..235.0).contains(&l) {
                    mr += r;
                    mg += g;
                    mb += b;
                    mn += 1.0;
                }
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

        let info = self.info().cloned();
        // Sin nada brillante a la vista (aún no apuntas a la luna): subir la exposición poco a poco
        // para que la vista previa no se quede negra.
        if self.settings.scene == Scene::Moon
            && let Some(info) = info.as_ref()
            && info.manual_sensor()
            && a.max <= 30.0
        {
            self.moon_exp = ((self.moon_exp as f32 * 1.35) as i64)
                .clamp(info.exposure.0, 33_000_000.min(info.exposure.1));
        }
        // Bajo el agua: balance de gris promedio propio, suave y con límites (con control de color).
        if self.settings.scene == Scene::Underwater
            && let Some(info) = info.as_ref()
            && info.manual_color()
            && mn > (w * h) as f32 * 0.2
        {
            let live = self.live();
            if let Some(auto) = live.awb_gains {
                let cur = self.uw_gains.unwrap_or(auto);
                let (r, g, b) = (mr / mn, mg / mn, mb / mn);
                // Meta un poco fría (rojo al 93 %, azul al 105 %): se deja algo del tono del agua
                // para que se vea natural. El exponente suaviza cada paso.
                let kr = (0.93 * g / r.max(1.0)).powf(0.85).clamp(0.8, 1.6);
                let kb = (1.05 * g / b.max(1.0)).powf(0.85).clamp(0.7, 1.25);
                let target = [
                    (cur[0] * kr).clamp(auto[0] * 0.8, auto[0] * 4.0),
                    cur[1],
                    cur[2],
                    (cur[3] * kb).clamp(auto[3] * 0.5, auto[3] * 2.0),
                ];
                let next = [
                    cur[0] + (target[0] - cur[0]) * 0.35,
                    cur[1],
                    cur[2],
                    cur[3] + (target[3] - cur[3]) * 0.35,
                ];
                let change = ((next[0] / cur[0]) - 1.0).abs().max(((next[3] / cur[3]) - 1.0).abs());
                if self.uw_gains.is_none() || change > 0.015 {
                    self.uw_gains = Some(next);
                }
            }
        }
        // Pro con solo ISO o solo velocidad fija: la app calcula el otro con su propio medidor.
        // Solo se corrige cuando el cuadro analizado ya trae la exposición pedida (si no, se pasa).
        if self.settings.scene == Scene::Pro
            && self.pro.iso.is_some() != self.pro.shutter.is_some()
            && let Some(info) = info.as_ref()
            && let Some((t, iso)) = self.pro_exposure(info)
        {
            let live = self.live();
            let req = t as f64 * iso as f64;
            let got = live.exposure_ns as f64 * live.iso as f64;
            if got > 0.0 && (got / req - 1.0).abs() < 0.12 {
                let step = if info.ae_step > 0.0 { info.ae_step } else { 1.0 / 3.0 };
                let target = (118.0 * 2f32.powf(self.ev as f32 * step)).clamp(30.0, 220.0);
                let mut k = (target / a.mean.max(1.0)).powf(0.7).clamp(0.7, 1.4);
                if a.mean > 235.0 {
                    k = 0.6;
                }
                if (k - 1.0).abs() > 0.04 {
                    let (lo, hi) = match (self.pro.iso, self.pro.shutter) {
                        (Some(i), _) => {
                            (i as f64 * info.exposure.0 as f64, i as f64 * self.pro_max_auto_t(info) as f64)
                        }
                        (_, Some(t)) => (t as f64 * info.iso.0 as f64, t as f64 * info.iso.1 as f64),
                        _ => (req, req),
                    };
                    self.pro.product = (req * k as f64).clamp(lo, hi.max(lo));
                }
            }
        }

        // Lazo de exposición de la luna (con control manual del sensor).
        if self.settings.scene == Scene::Moon
            && let Some(info) = info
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
        if self.is_recording() || self.stackw.is_busy() || self.hold.is_some() {
            return;
        }
        let prev = self.settings.scene;
        self.settings.scene = scene;
        self.focus = None;
        self.mf = None;
        self.mf_at = None;
        self.ev = 0;
        self.interval = None;
        self.hint_at = Some(Instant::now());
        self.suggestion = None;
        self.uw_gains = None;
        self.mf_panel = false;
        if scene.close_up() {
            self.legend_at = Some(Instant::now());
        }
        let range = self
            .main_index()
            .and_then(|m| self.cam.as_ref().and_then(|c| c.cams.get(m)).map(|i| i.zoom))
            .unwrap_or((1.0, 1.0));
        // Macro usa la lente principal con 2× (enfoca sola, tiene enfoque manual y mucha más
        // resolución). La lente macro dedicada, de enfoque fijo y 2 MP, queda en el botón 🔬.
        self.zoom = match scene {
            Scene::Insects | Scene::Macro => 2.0f32.clamp(range.0, range.1),
            Scene::Moon => 4.0f32.clamp(range.0, range.1),
            _ => 1.0f32.clamp(range.0, range.1),
        };
        if self.selected_cam.is_some() && scene != prev {
            self.selected_cam = None;
        }
        if scene == Scene::Moon {
            self.moon_exp = 8_000_000;
        }
        self.save_settings();
    }

    /// Al fijar ISO o velocidad por primera vez, partir de la exposición que tenía la cámara.
    fn seed_pro_product(&mut self) {
        if self.pro.iso.is_none() && self.pro.shutter.is_none() {
            let live = self.live();
            if live.exposure_ns > 0 && live.iso > 0 {
                self.pro.product = live.exposure_ns as f64 * live.iso as f64;
            }
        }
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
                        self.interval = None;
                        self.mf_panel = false;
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
                        self.interval = None;
                        self.mf = None;
                        self.uw_gains = None;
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
                    // Apagada → tercios → 4×4 → proporción áurea → apagada.
                    if !self.settings.grid {
                        self.settings.grid = true;
                        self.settings.grid_style = 1;
                    } else if self.settings.grid_style >= 3 {
                        self.settings.grid = false;
                    } else {
                        self.settings.grid_style += 1;
                    }
                    let msg = match (self.settings.grid, self.settings.grid_style) {
                        (false, _) => "Cuadrícula apagada",
                        (true, 1) => "Cuadrícula: tercios",
                        (true, 2) => "Cuadrícula: 4×4",
                        _ => "Cuadrícula: proporción áurea",
                    };
                    self.toast(msg);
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
                Action::CycleStab => {
                    if !self.is_recording() && !self.rec_finishing {
                        self.settings.stab = self.settings.stab.next();
                        self.eis_fallback = false;
                        let mode = self.settings.stab;
                        let supported = self.info().cloned().map(|i| self.eis_supported(&i)).unwrap_or(false);
                        let msg = match mode {
                            StabMode::Off => "Estabilizador apagado".to_string(),
                            StabMode::Standard => "Estabilizador estándar (el de la cámara)".to_string(),
                            m if !supported => format!(
                                "{}: no disponible con esta cámara (frontal o sin giroscopio); se usa el estándar",
                                m.label()
                            ),
                            StabMode::Super => {
                                "Súper estable: mide el movimiento en la imagen y con el giroscopio"
                                    .to_string()
                            }
                            StabMode::Locked => {
                                "Fijo: la toma se queda quieta como en un trípode".to_string()
                            }
                        };
                        self.toast(msg);
                        self.reset_stab();
                        self.applied = None;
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
                Action::FocusAt(u, v) => self.focus_at(u, v, false),
                Action::LockAt(u, v) => self.focus_at(u, v, true),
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
                    if !self.is_recording() && !self.busy_capturing() {
                        if idx != self.selected_cam {
                            self.mf = None;
                            self.uw_gains = None;
                        }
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
                Action::OpenDiagnostics => self.screen = Screen::Diagnostics,
                Action::OpenTutorial => {
                    if self.screen != Screen::Tutorial {
                        self.tut.back = self.screen;
                    }
                    self.tut.index = true;
                    self.screen = Screen::Tutorial;
                    self.settings.seen_welcome = true;
                    android::tts_init(&self.app);
                }
                Action::Help(id) => {
                    if let Some(i) = crate::tutorial::index_of(id) {
                        if self.screen != Screen::Tutorial {
                            self.tut.back = self.screen;
                        }
                        self.tut.idx = i;
                        self.tut.index = false;
                        self.tut.steps = 1;
                        self.tut.simple = false;
                        self.screen = Screen::Tutorial;
                        android::tts_init(&self.app);
                    }
                }
                Action::CloseTutorial => {
                    android::tts_stop();
                    self.screen = self.tut.back;
                    self.save_settings();
                }
                Action::TutSpeak(text) => {
                    let msg = if android::tts_speak(&text) {
                        "🔊 Leyendo… (toca 🔊 otra vez para repetir)"
                    } else {
                        android::tts_init(&self.app);
                        "La voz se está preparando. Toca 🔊 otra vez en unos segundos."
                    };
                    self.tut.voice_msg = Some((msg.to_string(), Instant::now()));
                }
                Action::TutTry(t) => {
                    use crate::tutorial::{ProTab, Try};
                    android::tts_stop();
                    self.screen = Screen::Camera;
                    let photo = |app: &mut App| {
                        if app.settings.capture != Capture::Photo && !app.is_recording() {
                            app.actions.push(Action::SetCapture(Capture::Photo));
                        }
                    };
                    match t {
                        Try::None => {}
                        Try::Photo => photo(self),
                        Try::Video => {
                            if self.settings.capture != Capture::Video {
                                self.actions.push(Action::SetCapture(Capture::Video));
                            }
                        }
                        Try::Scene(sc) => {
                            if self.settings.scene != sc {
                                self.actions.push(Action::SetScene(sc));
                            }
                        }
                        Try::Pro(tab) => {
                            photo(self);
                            if self.settings.scene != Scene::Pro {
                                self.actions.push(Action::SetScene(Scene::Pro));
                            }
                            self.pro.param = match tab {
                                ProTab::Iso => ProParam::Iso,
                                ProTab::Shutter => ProParam::Shutter,
                                ProTab::Focus => ProParam::Focus,
                                ProTab::Balance => ProParam::Awb,
                                ProTab::Ev => ProParam::Ev,
                                ProTab::Profile => ProParam::Profile,
                                ProTab::More => ProParam::More,
                            };
                        }
                        Try::Settings => self.screen = Screen::Settings,
                        Try::Diagnostics => self.screen = Screen::Diagnostics,
                    }
                }
                Action::WelcomeDone => {
                    self.settings.seen_welcome = true;
                    self.save_settings();
                }
                Action::CloseSettings => {
                    self.screen =
                        if self.screen == Screen::Diagnostics { Screen::Settings } else { Screen::Camera };
                    self.save_settings();
                }
                Action::SettingsChanged => {
                    self.settings = self.settings.clone().sanitized();
                    self.save_settings();
                    self.applied = None;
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
                Action::ProIso(v) => {
                    self.seed_pro_product();
                    self.pro.iso = v;
                }
                Action::ProShutter(v) => {
                    self.seed_pro_product();
                    self.pro.shutter = v;
                }
                Action::ManualFocus(d) => {
                    self.mf = d;
                    self.mf_at = d.map(|_| Instant::now());
                    if d.is_some() {
                        self.focus = None;
                    }
                }
                Action::ProWb(w) => self.pro.wb = w,
                Action::ProParam(p) => self.pro.param = p,
                Action::SetProfile(p) => {
                    self.settings.profile = p;
                    self.save_settings();
                }
                Action::HoldBurst(on) => {
                    if on {
                        if self.settings.capture == Capture::Photo
                            && matches!(self.shot, Shot::Idle)
                            && !self.stackw.is_busy()
                            && self.interval.is_none()
                            && !self.stack_photo()
                            && let Some(info) = self.info().cloned()
                        {
                            self.begin_shot(&info, Plan::Hold);
                        }
                    } else if self.hold.is_some() {
                        self.end_hold();
                    } else if let Shot::Prepare { since, seq0, trig0, af, ae, plan: Plan::Hold, unlock } =
                        self.shot
                    {
                        // Se soltó antes de terminar de enfocar: una sola foto (ya enfocada).
                        self.shot = Shot::Prepare { since, seq0, trig0, af, ae, plan: Plan::Single, unlock };
                        self.hold_ended = Some(Instant::now());
                    }
                }
                Action::StartInterval => {
                    if self.settings.capture == Capture::Photo && matches!(self.shot, Shot::Idle) {
                        self.interval = Some((Instant::now(), 0));
                        let (n, t) = (self.settings.interval_count, self.settings.interval_s);
                        self.toast(format!("Intervalómetro: {n} fotos, una cada {t} s"));
                    }
                }
                Action::StopInterval => self.interval = None,
                Action::StartSelfTest => self.start_selftest(),
                Action::StopSelfTest => self.finish_selftest(true),
                Action::ClearLog => crate::logbuf::clear(),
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
        let aspect = if self.settings.capture == Capture::Video { 16.0 / 9.0 } else { self.photo_aspect() };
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
        let video = self.settings.capture == Capture::Video;
        let want_analysis = self.analysis_at.elapsed() > Duration::from_millis(200);
        let peaking_on = self.peaking_on();
        let stab_h = self.stab_h;
        let peak_noise = ((self.live().iso as f32 - 800.0) / 6400.0).clamp(0.0, 1.0) * 0.06;
        let loupe = self.loupe();
        let want_thumb = self.want_thumb;
        let mut analysis_px = None;
        let mut thumb_px = None;
        {
            let gfx = self.gfx.as_mut().expect("gfx");
            gfx.begin_frame();
            if let (Some(buf), Some(info)) = (preview, info.as_ref()) {
                let (ms, mt) = camera::stream_transform(info.orientation, info.is_front());
                // Giro de la pantalla y, encima, la corrección del estabilizador (si está activo).
                let base = [ms[0], ms[1], ms[2], mt[0], mt[1], mt[2], 0.0, 0.0, 1.0];
                let m = match stab_h {
                    Some(h) => stab::compose(&h, &base),
                    None => base,
                };
                let r = self.layout.preview;
                let style = PreviewStyle {
                    rect: [r.min.x * ppp, r.min.y * ppp, r.width() * ppp, r.height() * ppp],
                    ms: [m[0], m[1], m[2]],
                    mt: [m[3], m[4], m[5]],
                    mw: [m[6], m[7], m[8]],
                    peaking: peaking_on,
                    zebra: self.settings.zebra,
                    peak_color: self.settings.peaking_rgb(),
                    // Con ISO alto hay más grano: el contorno pide bordes más marcados.
                    noise: peak_noise,
                };
                if self.screen == Screen::Camera {
                    gfx.draw_preview(&buf, &style);
                    // Lupa al mover el enfoque a mano: la zona de enfoque ampliada ×3.
                    if let Some(l) = loupe {
                        let (c, dst) = l;
                        let half = (1.0 / 6.0, 1.0 / 6.0);
                        let c = (c.0.clamp(half.0, 1.0 - half.0), c.1.clamp(half.1, 1.0 - half.1));
                        let d = [dst.min.x * ppp, dst.min.y * ppp, dst.width() * ppp, dst.height() * ppp];
                        gfx.draw_loupe(&buf, &style, d, c, half);
                    }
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

    /// Contorno de enfoque: siempre (si se pidió), en escenas de cerca, o mientras se enfoca a mano.
    pub fn peaking_on(&self) -> bool {
        let s = &self.settings;
        s.peaking
            || (s.scene.close_up() && s.peaking_closeup)
            || self.mf_adjusting()
            || (s.scene == Scene::Pro && self.mf.is_some())
    }

    pub fn mf_adjusting(&self) -> bool {
        self.mf_at.map(|t| t.elapsed() < Duration::from_millis(2500)).unwrap_or(false)
    }

    /// Lupa: (centro en la vista previa, rectángulo en pantalla) mientras se enfoca a mano.
    pub fn loupe(&self) -> Option<((f32, f32), egui::Rect)> {
        if !self.mf_adjusting() || self.screen != Screen::Camera {
            return None;
        }
        let pr = self.layout.preview;
        let side = (pr.width() * 0.42).min(170.0);
        let dst =
            egui::Rect::from_min_size(egui::pos2(pr.min.x + 10.0, pr.min.y + 64.0), egui::vec2(side, side));
        let c = self.focus.map(|f| f.uv).unwrap_or((0.5, 0.5));
        Some((c, dst))
    }

    fn animating(&self) -> bool {
        self.is_recording()
            || !matches!(self.shot, Shot::Idle)
            || self.flash_at.map(|t| t.elapsed() < Duration::from_millis(400)).unwrap_or(false)
            || self.toasts.iter().any(|(_, t)| t.elapsed() < Duration::from_secs(3))
            || matches!(self.updater.get(), UpdState::Checking | UpdState::Downloading { .. })
            || self.interval.is_some()
            || self.selftest.is_some()
            || self.shutter_down.is_some()
            || self.mf_adjusting()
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
                    && self.perm == Perm::Granted
                    && self.selftest.is_none() =>
            {
                if k.action() == KeyAction::Down && k.repeat_count() == 0 {
                    self.actions.push(Action::Shutter);
                    self.redraw = true;
                }
                InputStatus::Handled
            }
            Keycode::Back => {
                if self.selftest.is_some() {
                    if k.action() == KeyAction::Up {
                        self.actions.push(Action::StopSelfTest);
                        self.redraw = true;
                    }
                    InputStatus::Handled
                } else if self.screen != Screen::Camera {
                    if k.action() == KeyAction::Up {
                        if self.screen == Screen::Tutorial && !self.tut.index {
                            // Atrás desde un tema: primero a la lista de temas.
                            android::tts_stop();
                            self.tut.index = true;
                        } else {
                            self.actions.push(if self.screen == Screen::Tutorial {
                                Action::CloseTutorial
                            } else {
                                Action::CloseSettings
                            });
                        }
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
                    if let Some(t) = self.selftest.as_mut() {
                        t.saved += 1;
                        self.test_media.push(uri.clone());
                    }
                    self.last_media = Some((uri, mime));
                    if video {
                        self.toast("Video guardado en la galería");
                    }
                }
                AppEvent::Error(m) => {
                    if let Some(t) = self.selftest.as_mut() {
                        t.error = Some(m.clone());
                    }
                    self.toast(m)
                }
                AppEvent::Info(m) => self.toast(m),
                AppEvent::JpegArrived => {
                    if let Some(h) = self.hold.as_mut() {
                        h.inflight = h.inflight.saturating_sub(1);
                    } else if let Shot::Capturing { since, remaining } = self.shot {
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
                    if let Some(g) = self.gfx.as_mut() {
                        g.detach_encoder();
                    }
                    self.rec = None;
                    self.rec_finishing = false;
                    if self.configured.map(|k| k.encoder).unwrap_or(false) {
                        self.configured = None; // quitar la superficie del codificador
                    }
                    let fail = if let Some(m) = message {
                        self.toast(m.clone());
                        (!ok).then_some(m)
                    } else if !ok {
                        self.toast("La grabación falló.");
                        Some("La grabación falló.".to_string())
                    } else {
                        None
                    };
                    if let (Some(t), Some(m)) = (self.selftest.as_mut(), fail) {
                        t.error = Some(m);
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
        self.pull_frames();
        self.drain_events();
        self.update_shot();
        self.check_too_close();
        if self.hold.is_some()
            && let Some(info) = self.info().cloned()
        {
            self.hold_step(&info);
        }
        if self.selftest.is_some() {
            self.selftest_step();
        }
        if !self.actions.is_empty() {
            self.handle_actions();
        }
        let due = self.repaint_at.map(|t| Instant::now() >= t).unwrap_or(false);
        if self.redraw || due || self.animating() {
            self.render();
        }
    }

    // ------------------------------------------------------------------ Autoprueba

    /// Prueba cada escena en foto y en video, y anota qué funcionó.
    fn start_selftest(&mut self) {
        if self.selftest.is_some() || self.rec.is_some() || self.busy_capturing() {
            self.toast("Espera a que termine la foto o el video actual.");
            return;
        }
        if self.perm != Perm::Granted {
            self.toast("Primero da permiso de cámara.");
            return;
        }
        let mut cases = Vec::new();
        for cap in [Capture::Photo, Capture::Video] {
            for sc in Scene::ALL {
                let label = match cap {
                    Capture::Photo => format!("{} {} · foto", sc.icon(), sc.label()),
                    Capture::Video => format!("{} {} · video", sc.icon(), sc.label()),
                };
                cases.push(TestCase { label, capture: cap, scene: sc, state: TestState::Pending });
            }
        }
        let restore = self.settings.clone();
        self.interval = None;
        self.screen = Screen::Camera;
        self.test_media.clear();
        self.settings.flash = Flash::Off;
        self.settings.timer_s = 0;
        self.settings.video_kind = VideoKind::Normal;
        log::info!("Autoprueba: {} pruebas", cases.len());
        let now = Instant::now();
        self.selftest = Some(SelfTest {
            cases,
            idx: 0,
            phase: TestPhase::Prepare { since: now },
            saved: 0,
            frames_at_start: 0,
            started: now,
            restore,
            error: None,
        });
        self.selftest_apply_case();
    }

    fn selftest_apply_case(&mut self) {
        let frames = self.shared.preview_frames.load(std::sync::atomic::Ordering::Relaxed);
        let Some(t) = self.selftest.as_mut() else { return };
        let Some(case) = t.cases.get_mut(t.idx) else { return };
        case.state = TestState::Running;
        let (cap, scene) = (case.capture, case.scene);
        t.phase = TestPhase::Prepare { since: Instant::now() };
        t.saved = 0;
        t.error = None;
        t.frames_at_start = frames;
        log::info!("Autoprueba {}: {:?} {:?}", t.idx + 1, scene, cap);
        self.settings.capture = cap;
        self.set_scene(scene);
    }

    fn selftest_result(&mut self, ok: bool, msg: String) {
        let Some(t) = self.selftest.as_mut() else { return };
        if let Some(c) = t.cases.get_mut(t.idx) {
            log::info!("Autoprueba {}: {} → {} {msg}", t.idx + 1, c.label, if ok { "bien" } else { "FALLÓ" });
            c.state = if ok { TestState::Ok(msg) } else { TestState::Failed(msg) };
        }
        t.idx += 1;
        if t.idx >= t.cases.len() {
            self.finish_selftest(false);
        } else {
            self.selftest_apply_case();
        }
    }

    /// El último aviso mostrado desde `since` (para explicar un fallo).
    fn toast_since(&self, since: Instant) -> Option<String> {
        self.toasts.iter().rev().find(|(_, t)| *t >= since).map(|(m, _)| m.clone())
    }

    fn selftest_step(&mut self) {
        let Some(t) = self.selftest.as_ref() else { return };
        let Some(case) = t.cases.get(t.idx).cloned() else {
            self.finish_selftest(false);
            return;
        };
        let (phase, saved, error, f0) = (t.phase, t.saved, t.error.clone(), t.frames_at_start);
        let frames = self.shared.preview_frames.load(std::sync::atomic::Ordering::Relaxed);
        match phase {
            TestPhase::Prepare { since } => {
                let ready = since.elapsed() > Duration::from_millis(1500)
                    && self.preview.is_some()
                    && frames >= f0 + 15
                    && self.cam.as_ref().map(|c| c.has_session()).unwrap_or(false)
                    && matches!(self.shot, Shot::Idle)
                    && !self.stackw.is_busy()
                    && self.rec.is_none();
                if ready {
                    let now = Instant::now();
                    if let Some(t) = self.selftest.as_mut() {
                        t.phase = match case.capture {
                            Capture::Photo => TestPhase::Shoot { since: now },
                            Capture::Video => TestPhase::Recording { since: now },
                        };
                        t.frames_at_start = frames;
                    }
                    match case.capture {
                        Capture::Photo => {
                            self.take_photo();
                            if matches!(self.shot, Shot::Idle) {
                                let why = self.toast_since(now).unwrap_or_else(|| "No disparó".into());
                                self.selftest_result(false, why);
                            }
                        }
                        Capture::Video => {
                            self.start_recording();
                            if self.rec.is_none() {
                                let why =
                                    self.toast_since(now).unwrap_or_else(|| "No empezó a grabar".into());
                                self.selftest_result(false, why);
                            }
                        }
                    }
                } else if since.elapsed() > Duration::from_secs(12) {
                    let why = self
                        .cam_status
                        .clone()
                        .or_else(|| self.toast_since(since))
                        .unwrap_or_else(|| "La cámara no quedó lista (sin vista previa)".into());
                    self.selftest_result(false, why);
                }
            }
            TestPhase::Shoot { since } => {
                let idle = matches!(self.shot, Shot::Idle) && !self.stackw.is_busy();
                if let Some(e) = error {
                    if idle {
                        self.selftest_result(false, e);
                    }
                } else if saved >= 1 && idle {
                    let preview_ok = frames > f0;
                    let msg = format!(
                        "{:.1} s{}",
                        since.elapsed().as_secs_f32(),
                        if preview_ok { "" } else { " (la vista previa se detuvo)" }
                    );
                    self.selftest_result(preview_ok, msg);
                } else if since.elapsed() > Duration::from_secs(35) {
                    let why = self
                        .toast_since(since)
                        .unwrap_or_else(|| "No se guardó la foto (tiempo agotado)".into());
                    self.shot = Shot::Idle;
                    self.selftest_result(false, why);
                }
            }
            TestPhase::Recording { since } => {
                if self.rec.is_some() {
                    if !self.rec_finishing && since.elapsed() > Duration::from_secs(3) {
                        self.stop_recording();
                    } else if since.elapsed() > Duration::from_secs(25) {
                        self.stop_recording();
                        self.selftest_result(false, "El video no terminó de guardarse".into());
                    }
                } else if saved >= 1 {
                    let msg = format!("{:.1} s", since.elapsed().as_secs_f32());
                    self.selftest_result(error.is_none(), error.unwrap_or(msg));
                } else if since.elapsed() > Duration::from_secs(1) {
                    let why = error
                        .or_else(|| self.toast_since(since))
                        .unwrap_or_else(|| "El video no se guardó".into());
                    self.selftest_result(false, why);
                }
            }
        }
    }

    fn finish_selftest(&mut self, stopped: bool) {
        let Some(t) = self.selftest.take() else { return };
        if self.rec.is_some() {
            self.stop_recording();
        }
        self.interval = None;
        let restore = t.restore.clone();
        self.settings = restore;
        self.selected_cam = None;
        self.zoom = 1.0;
        let scene = self.settings.scene;
        self.set_scene(scene);
        if self.settings.test_cleanup {
            for uri in self.test_media.drain(..) {
                android::media_delete(&uri);
            }
            self.last_media = None;
            self.thumb = None;
        }
        self.test_media.clear();
        let total = t.cases.len();
        let ok = t.cases.iter().filter(|c| matches!(c.state, TestState::Ok(_))).count();
        let done =
            t.cases.iter().filter(|c| !matches!(c.state, TestState::Pending | TestState::Running)).count();
        log::info!(
            "Autoprueba terminada: {ok}/{total} bien en {:.0} s{}",
            t.started.elapsed().as_secs_f32(),
            if stopped { " (detenida)" } else { "" }
        );
        self.last_test = t.cases;
        self.toast(if stopped {
            format!("Autoprueba detenida: {ok}/{done} bien")
        } else {
            format!("Autoprueba: {ok} de {total} bien")
        });
        self.save_settings();
        self.screen = Screen::Diagnostics;
    }

    /// Toma los cuadros nuevos de la cámara. Con el estabilizador propio, todos y en orden: cada
    /// uno se corrige y, si se está grabando, se dibuja en el codificador.
    fn pull_frames(&mut self) {
        let Some(info) = self.info().cloned() else { return };
        let eis = self.eis_active(&info);
        let frames = match self.cam.as_mut() {
            Some(c) => c.poll_frames(eis),
            None => return,
        };
        if frames.is_empty() {
            return;
        }
        self.redraw = true;
        if eis {
            let recording = self.rec.as_ref().map(|r| !r.is_paused()).unwrap_or(false) && !self.rec_finishing;
            for buf in &frames {
                let h = self.stab_matrix(&info, buf);
                self.stab_h = Some(h);
                if recording
                    && let Some(g) = self.gfx.as_mut()
                    && g.has_encoder()
                {
                    let style = PreviewStyle {
                        rect: [0.0; 4],
                        ms: [h[0], h[1], h[2]],
                        mt: [h[3], h[4], h[5]],
                        mw: [h[6], h[7], h[8]],
                        peaking: false,
                        zebra: false,
                        peak_color: [0.0; 3],
                        noise: 0.0,
                    };
                    g.draw_to_encoder(buf, &style, buf.ts);
                }
            }
        } else {
            self.stab_h = None;
        }
        self.preview = frames.last().copied();
    }

    fn shutdown(&mut self) {
        android::tts_shutdown();
        if let Some(g) = self.gfx.as_mut() {
            g.detach_encoder();
        }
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
    crate::logbuf::init();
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
