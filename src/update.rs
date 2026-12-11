//! Actualizaciones automáticas desde GitHub Releases: revisa, descarga con el DownloadManager del
//! sistema (con su notificación) y abre el instalador de Android.

use crate::android;
use crate::bus::{AppEvent, Bus};
use crate::version::{self, Release, Version};
use android_activity::AndroidApp;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum UpdState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading { release: Release, progress: f32 },
    Ready { release: Release, download_id: i64 },
    Error(String),
}

pub struct Updater {
    pub state: Arc<Mutex<UpdState>>,
    bus: Bus,
}

impl Updater {
    pub fn new(bus: Bus) -> Updater {
        Updater { state: Arc::new(Mutex::new(UpdState::Idle)), bus }
    }

    pub fn get(&self) -> UpdState {
        self.state.lock().map(|s| s.clone()).unwrap_or(UpdState::Idle)
    }

    fn set(state: &Arc<Mutex<UpdState>>, bus: &Bus, v: UpdState) {
        if let Ok(mut s) = state.lock() {
            *s = v;
        }
        bus.send(AppEvent::UpdateChanged);
    }

    pub fn busy(&self) -> bool {
        matches!(self.get(), UpdState::Checking | UpdState::Downloading { .. })
    }

    /// Consulta GitHub en segundo plano.
    pub fn check(&self) {
        if self.busy() {
            return;
        }
        let state = self.state.clone();
        let bus = self.bus.clone();
        Self::set(&state, &bus, UpdState::Checking);
        let _ = std::thread::Builder::new().name("actualizar".into()).spawn(move || {
            android::attach_thread();
            let url = format!("https://api.github.com/repos/{}/releases/latest", version::REPO);
            let result = android::http_get(&url, "application/vnd.github+json");
            let next = match result {
                Ok((200, body)) => match version::parse_latest_release(&String::from_utf8_lossy(&body)) {
                    Ok(rel) if rel.version > Version::current() => UpdState::Available(rel),
                    Ok(_) => UpdState::UpToDate,
                    Err(e) => UpdState::Error(e),
                },
                Ok((code, _)) => UpdState::Error(version::http_error_message(code)),
                Err(_) => UpdState::Error("Sin conexión a internet.".into()),
            };
            Self::set(&state, &bus, next);
        });
    }

    /// Descarga el APK y, al terminar, abre el instalador.
    pub fn download(&self, app: &AndroidApp) {
        let release = match self.get() {
            UpdState::Available(r) => r,
            UpdState::Error(_) | UpdState::Idle | UpdState::UpToDate | UpdState::Checking => return,
            UpdState::Downloading { .. } => return,
            UpdState::Ready { download_id, .. } => {
                android::install_download(app, download_id);
                return;
            }
        };
        if !android::can_install_packages() {
            android::open_install_permission(app);
            self.bus.send(AppEvent::Info(
                "Activa \"Permitir de esta fuente\" y vuelve a tocar Descargar.".into(),
            ));
            return;
        }
        // Borra APKs viejos de descargas anteriores.
        if let Some(dir) = app.external_data_path()
            && let Ok(rd) = std::fs::read_dir(dir.join("Download"))
        {
            for e in rd.flatten() {
                if e.path().extension().map(|x| x == "apk").unwrap_or(false) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let state = self.state.clone();
        let bus = self.bus.clone();
        let app = app.clone();
        Self::set(&state, &bus, UpdState::Downloading { release: release.clone(), progress: 0.0 });
        let _ = std::thread::Builder::new().name("descarga".into()).spawn(move || {
            android::attach_thread();
            let file = format!("Lente-{}.apk", release.version);
            let id = match android::download_enqueue(
                &release.apk_url,
                &format!("Lente {}", release.version),
                &file,
            ) {
                Ok(id) => id,
                Err(e) => {
                    Self::set(&state, &bus, UpdState::Error(format!("No se pudo iniciar la descarga: {e}")));
                    return;
                }
            };
            let mut last = -1.0f32;
            loop {
                std::thread::sleep(Duration::from_millis(400));
                match android::download_query(id) {
                    Ok((8, _, _)) => {
                        Self::set(
                            &state,
                            &bus,
                            UpdState::Ready { release: release.clone(), download_id: id },
                        );
                        android::install_download(&app, id);
                        return;
                    }
                    Ok((16, _, _)) | Ok((0, _, _)) => {
                        android::download_remove(id);
                        Self::set(
                            &state,
                            &bus,
                            UpdState::Error("La descarga falló. Revisa tu conexión.".into()),
                        );
                        return;
                    }
                    Ok((_, sofar, total)) => {
                        let total = if total > 0 { total } else { release.apk_size as i64 };
                        let p = if total > 0 { (sofar as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                        if (p - last).abs() > 0.01 {
                            last = p;
                            Self::set(
                                &state,
                                &bus,
                                UpdState::Downloading { release: release.clone(), progress: p },
                            );
                        }
                    }
                    Err(e) => {
                        Self::set(&state, &bus, UpdState::Error(format!("Error en la descarga: {e}")));
                        return;
                    }
                }
            }
        });
    }
}
