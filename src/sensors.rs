//! Acelerómetro: hacia dónde está girado el celular (para orientar fotos y videos), nivel del
//! horizonte y si está quieto (tripié), que permite exposiciones más largas de noche.
//! Giroscopio (200 por segundo): para el estabilizador propio y el "disparo estable".

use crate::stab::GyroLog;
use ndk_sys as ffi;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

#[derive(Default)]
pub struct Motion {
    /// 0, 90, 180 o 270: giro del equipo en sentido horario respecto a vertical.
    pub snapped: AtomicI32,
    /// Ángulo continuo (grados) para el nivel.
    angle_bits: AtomicU32,
    /// Desviación de la gravedad en los últimos ~2 s (m/s²); baja = quieto.
    shake_bits: AtomicU32,
    /// ¿Está boca arriba/abajo? (el ángulo no sirve).
    pub flat: AtomicBool,
    /// Lecturas integradas del giroscopio.
    pub gyro: Mutex<GyroLog>,
    pub has_gyro: AtomicBool,
}

impl Motion {
    pub fn angle(&self) -> f32 {
        f32::from_bits(self.angle_bits.load(Ordering::Relaxed))
    }
    pub fn shake(&self) -> f32 {
        f32::from_bits(self.shake_bits.load(Ordering::Relaxed))
    }
    /// Inclinación respecto al horizonte más cercano (grados, con signo).
    pub fn tilt(&self) -> f32 {
        let a = self.angle();
        let s = self.snapped.load(Ordering::Relaxed) as f32;
        let mut d = a - s;
        while d > 180.0 {
            d -= 360.0;
        }
        while d < -180.0 {
            d += 360.0;
        }
        d
    }
    pub fn is_steady(&self) -> bool {
        self.shake() < 0.035
    }
    /// Velocidad de giro suavizada (rad/s); sin giroscopio, infinita.
    pub fn turn_speed(&self) -> f64 {
        if !self.has_gyro.load(Ordering::Relaxed) {
            return f64::INFINITY;
        }
        self.gyro.lock().map(|g| g.speed).unwrap_or(f64::INFINITY)
    }
    /// El pulso está quieto (menos de ~2° por segundo).
    pub fn hand_steady(&self) -> bool {
        self.turn_speed() < 0.035
    }
}

pub struct Sensors {
    pub motion: Arc<Motion>,
    run: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Sensors {
    pub fn new() -> Sensors {
        let motion = Arc::new(Motion::default());
        motion.shake_bits.store(1.0f32.to_bits(), Ordering::Relaxed);
        Sensors { motion, run: Arc::new(AtomicBool::new(false)), handle: None }
    }

    pub fn start(&mut self, package: &str) {
        if self.handle.is_some() {
            return;
        }
        self.run.store(true, Ordering::Release);
        let run = self.run.clone();
        let motion = self.motion.clone();
        let pkg = CString::new(package).unwrap_or_default();
        self.handle = std::thread::Builder::new()
            .name("sensores".into())
            .spawn(move || unsafe { sensor_loop(pkg, run, motion) })
            .ok();
    }

    pub fn stop(&mut self) {
        self.run.store(false, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Sensors {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe fn sensor_loop(pkg: CString, run: Arc<AtomicBool>, motion: Arc<Motion>) {
    unsafe {
        // 1 = ALOOPER_PREPARE_ALLOW_NON_CALLBACKS: la cola de sensores no usa callback.
        let looper = ffi::ALooper_prepare(1);
        let mgr = ffi::ASensorManager_getInstanceForPackage(pkg.as_ptr());
        if mgr.is_null() || looper.is_null() {
            return;
        }
        let sensor = ffi::ASensorManager_getDefaultSensor(mgr, ffi::ASENSOR_TYPE_ACCELEROMETER);
        if sensor.is_null() {
            return;
        }
        let queue = ffi::ASensorManager_createEventQueue(mgr, looper, 1, None, std::ptr::null_mut());
        if queue.is_null() {
            return;
        }
        ffi::ASensorEventQueue_registerSensor(queue, sensor, 20_000, 0);
        // Giroscopio a 200 Hz (más rápido pide un permiso especial).
        let gyro = ffi::ASensorManager_getDefaultSensor(mgr, ffi::ASENSOR_TYPE_GYROSCOPE);
        if !gyro.is_null() && ffi::ASensorEventQueue_registerSensor(queue, gyro, 5_000, 0) >= 0 {
            motion.has_gyro.store(true, Ordering::Relaxed);
            if let Ok(mut g) = motion.gyro.lock() {
                g.clear();
            }
        } else {
            log::warn!("Sin giroscopio: el estabilizador propio no está disponible");
        }

        let mut g = [0.0f32, 9.8, 0.0];
        let mut mags: [f32; 100] = [9.8; 100];
        let mut mi = 0usize;
        let mut events: [ffi::ASensorEvent; 16] = std::mem::zeroed();
        while run.load(Ordering::Acquire) {
            ffi::ALooper_pollOnce(200, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            loop {
                let n = ffi::ASensorEventQueue_getEvents(queue, events.as_mut_ptr(), events.len());
                if n <= 0 {
                    break;
                }
                for ev in &events[..n as usize] {
                    let d = ev.__bindgen_anon_1.__bindgen_anon_1.data;
                    if ev.type_ == ffi::ASENSOR_TYPE_GYROSCOPE {
                        if let Ok(mut g) = motion.gyro.lock() {
                            g.push(ev.timestamp, [d[0], d[1], d[2]]);
                        }
                        continue;
                    }
                    let (x, y, z) = (d[0], d[1], d[2]);
                    // Filtro paso bajo para la gravedad.
                    let a = 0.2;
                    g[0] += a * (x - g[0]);
                    g[1] += a * (y - g[1]);
                    g[2] += a * (z - g[2]);
                    mags[mi % mags.len()] = (x * x + y * y + z * z).sqrt();
                    mi += 1;
                }
            }
            update(&motion, g, &mags);
        }
        ffi::ASensorEventQueue_disableSensor(queue, sensor);
        if !gyro.is_null() {
            ffi::ASensorEventQueue_disableSensor(queue, gyro);
        }
        motion.has_gyro.store(false, Ordering::Relaxed);
        ffi::ASensorManager_destroyEventQueue(mgr, queue);
    }
}

fn update(motion: &Motion, g: [f32; 3], mags: &[f32]) {
    // Igual que OrientationEventListener de Android.
    let (x, y, z) = (-g[0], -g[1], -g[2]);
    let planar = x * x + y * y;
    if planar * 4.0 >= z * z {
        let ang = (-y).atan2(x).to_degrees();
        let mut o = 90.0 - ang;
        while o >= 360.0 {
            o -= 360.0;
        }
        while o < 0.0 {
            o += 360.0;
        }
        motion.angle_bits.store(o.to_bits(), Ordering::Relaxed);
        motion.flat.store(false, Ordering::Relaxed);
        // Histéresis: cambia de posición solo al pasar 20° del punto medio.
        let cur = motion.snapped.load(Ordering::Relaxed) as f32;
        let mut diff = o - cur;
        while diff > 180.0 {
            diff -= 360.0;
        }
        while diff < -180.0 {
            diff += 360.0;
        }
        if diff.abs() > 65.0 {
            let snapped = (((o + 45.0) / 90.0).floor() as i32 * 90).rem_euclid(360);
            motion.snapped.store(snapped, Ordering::Relaxed);
        }
    } else {
        motion.flat.store(true, Ordering::Relaxed);
    }
    let n = mags.len() as f32;
    let mean = mags.iter().sum::<f32>() / n;
    let var = mags.iter().map(|m| (m - mean) * (m - mean)).sum::<f32>() / n;
    motion.shake_bits.store(var.sqrt().to_bits(), Ordering::Relaxed);
}
