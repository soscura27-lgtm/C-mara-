//! Canal de eventos de los hilos de trabajo (cámara, guardado, apilado, video, actualizaciones)
//! hacia el hilo principal, que es el único que toca la interfaz.

use android_activity::AndroidAppWaker;
use jni::objects::GlobalRef;
use std::sync::mpsc::{Receiver, Sender, channel};

pub enum AppEvent {
    /// Se guardó una foto o video en la galería.
    Saved { uri: GlobalRef, mime: &'static str, video: bool, name: String },
    /// Algo falló y hay que avisar con un mensaje corto.
    Error(String),
    /// Mensaje informativo corto.
    Info(String),
    /// Llegó una foto JPEG de la cámara (sirve para contar la ráfaga).
    JpegArrived,
    /// Avance del apilado: tomas recibidas / total.
    StackProgress { done: usize, total: usize },
    /// Terminó (bien o mal) el apilado.
    StackFinished { ok: bool },
    /// La grabación terminó; `ok` indica si el archivo quedó bien.
    RecordingFinished { ok: bool, message: Option<String> },
    /// El estado de las actualizaciones cambió.
    UpdateChanged,
}

#[derive(Clone)]
pub struct Bus {
    tx: Sender<AppEvent>,
    waker: AndroidAppWaker,
}

impl Bus {
    pub fn new(waker: AndroidAppWaker) -> (Bus, Receiver<AppEvent>) {
        let (tx, rx) = channel();
        (Bus { tx, waker }, rx)
    }

    pub fn send(&self, ev: AppEvent) {
        let _ = self.tx.send(ev);
        self.waker.wake();
    }

}
