//! Ajustes que se guardan entre sesiones (JSON en el almacenamiento interno de la app).

use crate::color::Profile;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Foto o video.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Capture {
    #[default]
    Photo,
    Video,
}

/// Escena (modo) de la cámara. Aplica igual a fotos y a videos.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Scene {
    #[default]
    Auto,
    Insects,
    Macro,
    Plants,
    Moon,
    Sunset,
    Night,
    Underwater,
    Pro,
}

impl Scene {
    pub const ALL: [Scene; 9] = [
        Scene::Auto,
        Scene::Insects,
        Scene::Macro,
        Scene::Plants,
        Scene::Moon,
        Scene::Sunset,
        Scene::Night,
        Scene::Underwater,
        Scene::Pro,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Scene::Auto => "Auto",
            Scene::Insects => "Insectos",
            Scene::Macro => "Macro",
            Scene::Plants => "Plantas",
            Scene::Moon => "Luna",
            Scene::Sunset => "Atardecer",
            Scene::Night => "Anochecer",
            Scene::Underwater => "Acuático",
            Scene::Pro => "Pro",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Scene::Auto => "☀",
            Scene::Insects => "🐞",
            Scene::Macro => "🔬",
            Scene::Plants => "🌿",
            Scene::Moon => "🌙",
            Scene::Sunset => "🌅",
            Scene::Night => "🌃",
            Scene::Underwater => "🐟",
            Scene::Pro => "🎯",
        }
    }

    /// Las escenas de foto que se procesan apilando varias tomas.
    pub fn uses_stacking(self) -> bool {
        matches!(
            self,
            Scene::Moon | Scene::Sunset | Scene::Night | Scene::Macro | Scene::Plants | Scene::Underwater
        )
    }

    /// Escenas de cerca, donde el enfoque es lo más importante.
    pub fn close_up(self) -> bool {
        matches!(self, Scene::Insects | Scene::Macro | Scene::Plants)
    }

    /// Escenas que pueden apilar el enfoque (varias tomas a distintas distancias).
    pub fn can_focus_stack(self) -> bool {
        matches!(self, Scene::Macro | Scene::Plants)
    }

    pub fn hint(self, capture: Capture) -> &'static str {
        match (self, capture) {
            (Scene::Auto, _) => "",
            (Scene::Insects, Capture::Photo) => {
                "Acércate despacio y toca el insecto para enfocar. El contorno de color marca lo nítido (◎ lo apaga)."
            }
            (Scene::Insects, Capture::Video) => "Enfoque cercano y contorno de nitidez.",
            (Scene::Macro, Capture::Photo) => {
                "Muy de cerca: toca para enfocar o mueve la barra ⌖. \"Apilar enfoque\" junta varias distancias en una foto nítida."
            }
            (Scene::Macro, Capture::Video) => "Enfoque cercano con contorno de nitidez.",
            (Scene::Plants, Capture::Photo) => {
                "Verdes más vivos y textura en las hojas. Para flores, prueba \"Apilar enfoque\"."
            }
            (Scene::Plants, Capture::Video) => "Colores de plantas más vivos.",
            (Scene::Moon, Capture::Photo) => {
                "Apunta a la luna: la exposición se ajusta sola. Usa el temporizador o apoya el celular."
            }
            (Scene::Moon, Capture::Video) => "Exposición automática para la luna y enfoque a infinito.",
            (Scene::Sunset, Capture::Photo) => {
                "Protege el cielo y rescata las sombras juntando varias tomas."
            }
            (Scene::Sunset, Capture::Video) => "Colores cálidos y cielo sin quemar.",
            (Scene::Night, Capture::Photo) => {
                "Mantén el celular firme unos segundos mientras junta las tomas."
            }
            (Scene::Night, Capture::Video) => {
                "Más luz y menos ruido; el video puede verse un poco más lento."
            }
            (Scene::Underwater, Capture::Photo) => {
                "Recupera el rojo y quita lo azul. Bajo el agua la pantalla no responde: dispara con los botones de volumen (usa funda sumergible)."
            }
            (Scene::Underwater, Capture::Video) => {
                "Corrige el color azul del agua. Graba con los botones de volumen (usa funda sumergible)."
            }
            (Scene::Pro, _) => "ISO, velocidad, enfoque, balance (también en Kelvin), perfil, RAW y más.",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Flash {
    #[default]
    Off,
    Auto,
    On,
    Torch,
}

impl Flash {
    pub fn next_photo(self) -> Flash {
        match self {
            Flash::Off => Flash::Auto,
            Flash::Auto => Flash::On,
            Flash::On => Flash::Torch,
            Flash::Torch => Flash::Off,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Flash::Off => "Flash: no",
            Flash::Auto => "Flash: auto",
            Flash::On => "Flash: sí",
            Flash::Torch => "Linterna",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum PhotoRes {
    /// Hasta ~12.6 MP: rápido y con el mejor ruido en este sensor.
    #[default]
    Standard,
    /// La mayor que ofrezca la cámara (hasta 50 MP).
    Max,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Aspect {
    #[default]
    R4x3,
    R16x9,
}

impl Aspect {
    pub fn ratio(self) -> f32 {
        match self {
            Aspect::R4x3 => 4.0 / 3.0,
            Aspect::R16x9 => 16.0 / 9.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Aspect::R4x3 => "4:3",
            Aspect::R16x9 => "16:9",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum VideoRes {
    Hd720,
    #[default]
    Fhd1080,
    Uhd2160,
}

impl VideoRes {
    pub fn size(self) -> (i32, i32) {
        match self {
            VideoRes::Hd720 => (1280, 720),
            VideoRes::Fhd1080 => (1920, 1080),
            VideoRes::Uhd2160 => (3840, 2160),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            VideoRes::Hd720 => "720p",
            VideoRes::Fhd1080 => "1080p",
            VideoRes::Uhd2160 => "4K",
        }
    }
}

/// Estabilizador de video.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum StabMode {
    Off,
    /// El de la cámara (EIS + OIS), también en la vista previa si el celular lo permite.
    #[default]
    Standard,
    /// Propio: mide el movimiento en la imagen y con el giroscopio; movimiento muy suave.
    Super,
    /// Propio: trípode virtual, la toma se queda fija.
    Locked,
}

impl StabMode {
    pub fn label(self) -> &'static str {
        match self {
            StabMode::Off => "Apagado",
            StabMode::Standard => "Estándar",
            StabMode::Super => "Súper estable",
            StabMode::Locked => "Fijo (trípode)",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            StabMode::Off => "no",
            StabMode::Standard => "E",
            StabMode::Super => "S",
            StabMode::Locked => "F",
        }
    }
    /// ¿Usa el estabilizador propio con giroscopio?
    pub fn gyro(self) -> bool {
        matches!(self, StabMode::Super | StabMode::Locked)
    }
    pub fn next(self) -> StabMode {
        match self {
            StabMode::Off => StabMode::Standard,
            StabMode::Standard => StabMode::Super,
            StabMode::Super => StabMode::Locked,
            StabMode::Locked => StabMode::Off,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum VideoKind {
    #[default]
    Normal,
    Timelapse,
    SlowMo,
}

impl VideoKind {
    pub fn label(self) -> &'static str {
        match self {
            VideoKind::Normal => "Normal",
            VideoKind::Timelapse => "Timelapse",
            VideoKind::SlowMo => "Cámara lenta",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub capture: Capture,
    pub scene: Scene,
    pub front: bool,
    pub flash: Flash,
    pub timer_s: u8,
    pub grid: bool,
    pub level: bool,
    pub histogram: bool,
    pub zebra: bool,
    pub peaking: bool,
    pub jpeg_quality: u8,
    pub photo_res: PhotoRes,
    pub burst_count: u8,
    pub volume_shutter: bool,
    pub shutter_sound: bool,
    pub haptics: bool,
    pub suggestions: bool,
    pub video_res: VideoRes,
    pub video_fps: u8,
    pub hevc: bool,
    pub stabilization: bool,
    /// Modo del estabilizador de video.
    pub stab: StabMode,
    /// Ya se pasó al estabilizador nuevo (Súper estable por defecto desde la 1.3.1). En archivos
    /// viejos no existe: vale `false` para hacer el cambio una vez.
    #[serde(default)]
    pub stab_v2: bool,
    /// Fotos: esperar a que el pulso esté quieto antes de disparar.
    pub steady_shot: bool,
    /// Fotos: estabilizar también la vista previa (la que da la cámara).
    pub stab_photo_preview: bool,
    pub audio: bool,
    pub video_kind: VideoKind,
    pub timelapse_factor: u16,
    pub auto_update: bool,
    pub last_update_check: u64,
    pub seen_welcome: bool,
    /// Contorno de enfoque en escenas de cerca y al enfocar a mano.
    pub peaking_closeup: bool,
    /// 0 rojo, 1 amarillo, 2 verde, 3 azul, 4 blanco.
    pub peaking_color: u8,
    /// 1 tercios, 2 proporción áurea, 3 cuadros 4x4.
    pub grid_style: u8,
    pub photo_aspect: Aspect,
    pub hdr_auto: bool,
    pub focus_stack: bool,
    pub raw: bool,
    /// 0 apagado, 3 o 5 fotos.
    pub bracket: u8,
    /// Intervalómetro: segundos entre fotos (0 apagado) y cuántas fotos (0 sin límite).
    pub interval_s: u16,
    pub interval_count: u16,
    pub profile: Profile,
    /// 0 normal, 1 alta, 2 máxima.
    pub video_quality: u8,
    /// Mantener el obturador = ráfaga continua.
    pub hold_burst: bool,
    /// Borrar las fotos y videos que hace la autoprueba.
    pub test_cleanup: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            capture: Capture::Photo,
            scene: Scene::Auto,
            front: false,
            flash: Flash::Off,
            timer_s: 0,
            grid: false,
            level: true,
            histogram: false,
            zebra: false,
            peaking: false,
            jpeg_quality: 95,
            photo_res: PhotoRes::Standard,
            burst_count: 5,
            volume_shutter: true,
            shutter_sound: true,
            haptics: true,
            suggestions: true,
            video_res: VideoRes::Fhd1080,
            video_fps: 30,
            hevc: false,
            stabilization: true,
            stab: StabMode::Super,
            stab_v2: true,
            steady_shot: true,
            stab_photo_preview: false,
            audio: true,
            video_kind: VideoKind::Normal,
            timelapse_factor: 10,
            auto_update: true,
            last_update_check: 0,
            seen_welcome: false,
            peaking_closeup: true,
            peaking_color: 0,
            grid_style: 1,
            photo_aspect: Aspect::R4x3,
            hdr_auto: false,
            focus_stack: false,
            raw: false,
            bracket: 0,
            interval_s: 5,
            interval_count: 20,
            profile: Profile::Normal,
            video_quality: 0,
            hold_burst: true,
            test_cleanup: true,
        }
    }
}

impl Settings {
    pub const TIMELAPSE_FACTORS: [u16; 5] = [5, 10, 30, 60, 120];
    pub const INTERVALS: [u16; 6] = [2, 5, 10, 30, 60, 300];

    /// Color del contorno de enfoque (RGB 0..1).
    pub fn peaking_rgb(&self) -> [f32; 3] {
        match self.peaking_color {
            1 => [1.0, 0.86, 0.1],
            2 => [0.2, 1.0, 0.35],
            3 => [0.25, 0.6, 1.0],
            4 => [1.0, 1.0, 1.0],
            _ => [1.0, 0.18, 0.15],
        }
    }

    pub fn load(path: &Path) -> Settings {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str::<Settings>(&text).map(|s| s.sanitized()).unwrap_or_default(),
            Err(_) => Settings::default(),
        }
    }

    /// Guarda de forma atómica (archivo temporal + rename) para no corromperlo si la app se cierra.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(|e| std::io::Error::other(e.to_string()))?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    /// Corrige valores fuera de rango (por si el archivo se editó a mano o viene de otra versión).
    pub fn sanitized(mut self) -> Settings {
        self.jpeg_quality = self.jpeg_quality.clamp(60, 100);
        self.burst_count = self.burst_count.clamp(1, 20);
        if ![0u8, 3, 10].contains(&self.timer_s) {
            self.timer_s = 0;
        }
        if ![30u8, 60].contains(&self.video_fps) {
            self.video_fps = 30;
        }
        if !Self::TIMELAPSE_FACTORS.contains(&self.timelapse_factor) {
            self.timelapse_factor = 10;
        }
        self.peaking_color = self.peaking_color.min(4);
        if !(1..=3).contains(&self.grid_style) {
            self.grid_style = 1;
        }
        if ![0u8, 3, 5].contains(&self.bracket) {
            self.bracket = 0;
        }
        if !Self::INTERVALS.contains(&self.interval_s) {
            self.interval_s = 5;
        }
        self.interval_count = self.interval_count.clamp(2, 999);
        self.video_quality = self.video_quality.min(2);
        // El estabilizador propio ahora también mide la imagen y funciona mucho mejor: quien tenía
        // el estándar (el de antes por defecto) pasa a Súper estable una vez.
        if !self.stab_v2 {
            if self.stab == StabMode::Standard {
                self.stab = StabMode::Super;
            }
            self.stab_v2 = true;
        }
        // Ajustes de versiones viejas: "estabilización" apagada = estabilizador apagado.
        if !self.stabilization {
            self.stab = StabMode::Off;
            self.stabilization = true;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("lente-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ajustes.json");
        let s = Settings { scene: Scene::Moon, timelapse_factor: 30, ..Default::default() };
        s.save(&path).unwrap();
        let l = Settings::load(&path);
        assert_eq!(l.scene, Scene::Moon);
        assert_eq!(l.timelapse_factor, 30);
        // Archivo de una versión vieja con campos faltantes y valores raros.
        std::fs::write(&path, r#"{"scene":"Night","jpeg_quality":7,"video_fps":24}"#).unwrap();
        let l = Settings::load(&path);
        assert_eq!(l.scene, Scene::Night);
        assert_eq!(l.jpeg_quality, 60);
        assert_eq!(l.video_fps, 30);
        assert!(l.auto_update);
        // Versión vieja con el estabilizador estándar: pasa a Súper estable una sola vez.
        std::fs::write(&path, r#"{"stab":"Standard"}"#).unwrap();
        let l = Settings::load(&path);
        assert_eq!(l.stab, StabMode::Super);
        assert!(l.stab_v2);
        l.save(&path).unwrap();
        std::fs::write(&path, r#"{"stab":"Standard","stab_v2":true}"#).unwrap();
        assert_eq!(Settings::load(&path).stab, StabMode::Standard);
        // Archivo dañado: valores por defecto.
        std::fs::write(&path, "{no es json").unwrap();
        assert_eq!(Settings::load(&path).scene, Scene::Auto);
        std::fs::remove_dir_all(&dir).ok();
    }
}
