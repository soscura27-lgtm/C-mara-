//! Ajustes que se guardan entre sesiones (JSON en el almacenamiento interno de la app).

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
    Moon,
    Sunset,
    Night,
    Pro,
}

impl Scene {
    pub const ALL: [Scene; 6] = [
        Scene::Auto,
        Scene::Insects,
        Scene::Moon,
        Scene::Sunset,
        Scene::Night,
        Scene::Pro,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Scene::Auto => "Auto",
            Scene::Insects => "Insectos",
            Scene::Moon => "Luna",
            Scene::Sunset => "Atardecer",
            Scene::Night => "Anochecer",
            Scene::Pro => "Pro",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Scene::Auto => "☀",
            Scene::Insects => "🐞",
            Scene::Moon => "🌙",
            Scene::Sunset => "🌅",
            Scene::Night => "🌃",
            Scene::Pro => "🎯",
        }
    }

    /// Las escenas de foto que se procesan apilando varias tomas.
    pub fn uses_stacking(self) -> bool {
        matches!(self, Scene::Moon | Scene::Sunset | Scene::Night)
    }

    pub fn hint(self, capture: Capture) -> &'static str {
        match (self, capture) {
            (Scene::Auto, _) => "",
            (Scene::Insects, Capture::Photo) => {
                "Acércate despacio. Toca el insecto para enfocarlo; el contorno rojo marca lo que está nítido."
            }
            (Scene::Insects, Capture::Video) => "Enfoque cercano y contorno de nitidez activados.",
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
            (Scene::Night, Capture::Video) => "Más luz y menos ruido; el video puede verse un poco más lento.",
            (Scene::Pro, _) => "Controla ISO, velocidad, enfoque y balance de blancos.",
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
    pub audio: bool,
    pub video_kind: VideoKind,
    pub timelapse_factor: u16,
    pub auto_update: bool,
    pub last_update_check: u64,
    pub seen_welcome: bool,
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
            audio: true,
            video_kind: VideoKind::Normal,
            timelapse_factor: 10,
            auto_update: true,
            last_update_check: 0,
            seen_welcome: false,
        }
    }
}

impl Settings {
    pub const TIMELAPSE_FACTORS: [u16; 5] = [5, 10, 30, 60, 120];

    pub fn load(path: &Path) -> Settings {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str::<Settings>(&text)
                .map(|s| s.sanitized())
                .unwrap_or_default(),
            Err(_) => Settings::default(),
        }
    }

    /// Guarda de forma atómica (archivo temporal + rename) para no corromperlo si la app se cierra.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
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
        let mut s = Settings::default();
        s.scene = Scene::Moon;
        s.timelapse_factor = 30;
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
        // Archivo dañado: valores por defecto.
        std::fs::write(&path, "{no es json").unwrap();
        assert_eq!(Settings::load(&path).scene, Scene::Auto);
        std::fs::remove_dir_all(&dir).ok();
    }
}
