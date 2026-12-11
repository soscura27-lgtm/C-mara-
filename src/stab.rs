//! Estabilizador propio con giroscopio (como el "Súper estable" de las cámaras de fábrica):
//! integra el giroscopio para saber cómo giró el celular en cada cuadro, calcula una cámara
//! "virtual" que se mueve suave y corrige cada cuadro con una homografía (recorte + giro).
//!
//! Rust puro, sin Android: se prueba en la PC.

use std::collections::VecDeque;

/// Cuaternión (w, x, y, z). Gira vectores del celular al mundo.
pub type Quat = [f64; 4];

pub const IDENTITY: Quat = [1.0, 0.0, 0.0, 0.0];

pub fn qmul(a: Quat, b: Quat) -> Quat {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
        a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
    ]
}

pub fn qconj(q: Quat) -> Quat {
    [q[0], -q[1], -q[2], -q[3]]
}

pub fn qnorm(q: Quat) -> Quat {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n <= 0.0 { IDENTITY } else { [q[0] / n, q[1] / n, q[2] / n, q[3] / n] }
}

/// Giro de `angle` radianes alrededor del eje `axis` (unitario).
pub fn qaxis(axis: [f64; 3], angle: f64) -> Quat {
    let (s, c) = (angle / 2.0).sin_cos();
    [c, axis[0] * s, axis[1] * s, axis[2] * s]
}

/// Giro de un vector de rotación (eje × ángulo).
pub fn qexp(v: [f64; 3]) -> Quat {
    let a = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if a < 1e-12 {
        return qnorm([1.0, v[0] / 2.0, v[1] / 2.0, v[2] / 2.0]);
    }
    qaxis([v[0] / a, v[1] / a, v[2] / a], a)
}

pub fn qslerp(a: Quat, b: Quat, t: f64) -> Quat {
    let mut d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let mut b = b;
    if d < 0.0 {
        d = -d;
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    if d > 0.9995 {
        return qnorm([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let th = d.acos();
    let s = th.sin();
    let (ka, kb) = (((1.0 - t) * th).sin() / s, (t * th).sin() / s);
    qnorm([a[0] * ka + b[0] * kb, a[1] * ka + b[1] * kb, a[2] * ka + b[2] * kb, a[3] * ka + b[3] * kb])
}

/// Ángulo (radianes) entre dos orientaciones.
pub fn qangle(a: Quat, b: Quat) -> f64 {
    let d = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]).abs().min(1.0);
    2.0 * d.acos()
}

/// Matriz 3x3 (filas) del giro.
pub fn qmat(q: Quat) -> [[f64; 3]; 3] {
    let [w, x, y, z] = q;
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

type M3 = [[f64; 3]; 3];

fn mmul(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

fn mtrans(a: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = a[j][i];
        }
    }
    r
}

fn mapply(m: &M3, p: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2],
    ]
}

fn minv(m: &M3) -> Option<M3> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-15 {
        return None;
    }
    let d = 1.0 / det;
    Some([
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * d,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * d,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * d,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * d,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * d,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * d,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * d,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * d,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * d,
        ],
    ])
}

// ------------------------------------------------------------------ Giroscopio

/// Historial de orientaciones integradas del giroscopio (los últimos segundos).
#[derive(Default)]
pub struct GyroLog {
    samples: VecDeque<(i64, Quat)>,
    last: Option<(i64, [f64; 3])>,
    q: Option<Quat>,
    /// Velocidad de giro suavizada (rad/s): para saber si el celular está quieto.
    pub speed: f64,
}

impl GyroLog {
    const KEEP_NS: i64 = 3_000_000_000;

    /// Una lectura del giroscopio: `t` en ns (reloj de arranque), `w` en rad/s (ejes del celular).
    pub fn push(&mut self, t: i64, w: [f32; 3]) {
        let w = [w[0] as f64, w[1] as f64, w[2] as f64];
        let mag = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt();
        self.speed += (mag - self.speed) * 0.08;
        let mut q = self.q.unwrap_or(IDENTITY);
        match self.last {
            Some((t0, w0)) if t > t0 => {
                let dt = ((t - t0) as f64 * 1e-9).min(0.05);
                // Punto medio entre la lectura anterior y esta.
                let wm = [(w0[0] + w[0]) * 0.5, (w0[1] + w[1]) * 0.5, (w0[2] + w[2]) * 0.5];
                q = qnorm(qmul(q, qexp([wm[0] * dt, wm[1] * dt, wm[2] * dt])));
            }
            Some((t0, _)) if t <= t0 => return, // fuera de orden: se ignora
            _ => {}
        }
        self.q = Some(q);
        self.last = Some((t, w));
        self.samples.push_back((t, q));
        while let Some(&(t0, _)) = self.samples.front() {
            if t - t0 > Self::KEEP_NS {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.last = None;
        self.q = None;
    }

    pub fn latest_time(&self) -> Option<i64> {
        self.samples.back().map(|s| s.0)
    }

    /// Orientación en el instante `t` (interpolada; un poco hacia adelante si aún no llega).
    pub fn at(&self, t: i64) -> Option<Quat> {
        let first = self.samples.front()?;
        if t <= first.0 {
            return if first.0 - t < 50_000_000 { Some(first.1) } else { None };
        }
        let last = self.samples.back()?;
        if t >= last.0 {
            let (lt, w) = self.last?;
            let dt = ((t - lt) as f64 * 1e-9).min(0.05);
            return Some(qnorm(qmul(last.1, qexp([w[0] * dt, w[1] * dt, w[2] * dt]))));
        }
        let i = self.samples.partition_point(|s| s.0 <= t);
        let (t0, q0) = self.samples[i - 1];
        let (t1, q1) = self.samples[i];
        let k = (t - t0) as f64 / (t1 - t0).max(1) as f64;
        Some(qslerp(q0, q1, k))
    }
}

// ------------------------------------------------------------------ Cámara

/// Geometría de la cámara para un cuadro.
#[derive(Clone, Copy, Debug)]
pub struct CamGeom {
    /// Tamaño del cuadro en píxeles (orientación del sensor).
    pub w: f64,
    pub h: f64,
    /// Distancia focal en píxeles de ese cuadro.
    pub f: f64,
    /// Filas: ejes de la imagen (x derecha, y abajo, z hacia la escena) en ejes del celular.
    pub dev_to_cam: M3,
}

/// Ejes de la imagen del sensor en ejes del celular (x derecha, y arriba, z hacia la pantalla),
/// para una cámara trasera con `orientation` grados (lo que hay que girar la imagen a la derecha
/// para verla derecha en vertical).
pub fn back_camera_axes(orientation: i32) -> M3 {
    let th = (orientation as f64).to_radians();
    let (s, c) = th.sin_cos();
    [[c, -s, 0.0], [-s, -c, 0.0], [0.0, 0.0, -1.0]]
}

/// Distancia focal en píxeles del cuadro: `focal_mm` y el ancho físico del sensor, el ancho del
/// arreglo de píxeles, el área activa y lo que cubre el cuadro (con su proporción y el zoom).
#[allow(clippy::too_many_arguments)]
pub fn focal_px(
    focal_mm: f64,
    sensor_w_mm: f64,
    pixel_w: f64,
    active_w: f64,
    active_h: f64,
    frame_w: f64,
    frame_h: f64,
    zoom: f64,
) -> f64 {
    let px_per_mm = pixel_w / sensor_w_mm.max(0.1);
    let covered_w = active_w.min(active_h * frame_w / frame_h.max(1.0)) / zoom.max(1.0);
    focal_mm * px_per_mm * frame_w / covered_w.max(1.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// Movimiento suave: sigue los paneos con calma y quita el temblor.
    Smooth,
    /// Trípode virtual: se queda fijo mientras el recorte alcance.
    Locked,
}

impl Style {
    /// Cuánto se recorta (más recorte, más margen para corregir).
    pub fn crop(self) -> f64 {
        match self {
            Style::Smooth => 1.2,
            Style::Locked => 1.35,
        }
    }
    fn tau(self) -> f64 {
        match self {
            Style::Smooth => 0.7,
            Style::Locked => f64::INFINITY,
        }
    }
}

/// La cámara virtual suave y el cálculo de la corrección de cada cuadro.
#[derive(Default)]
pub struct Stabilizer {
    virt: Option<(i64, Quat)>,
}

impl Stabilizer {
    pub fn reset(&mut self) {
        self.virt = None;
    }

    /// Homografía para el cuadro con instante (medio de la exposición) `t`: lleva coordenadas
    /// normalizadas de la salida (0..1, y hacia abajo) a coordenadas normalizadas del cuadro de
    /// la cámara. Filas de una matriz 3x3. `None` si no hay datos del giroscopio para ese instante.
    pub fn frame(&mut self, log: &GyroLog, t: i64, g: &CamGeom, style: Style) -> Option<[f32; 9]> {
        let real = log.at(t)?;
        let crop = style.crop();
        let virt = match self.virt {
            Some((t0, v)) if t > t0 && t - t0 < 500_000_000 => {
                let dt = (t - t0) as f64 * 1e-9;
                let a = 1.0 - (-dt / style.tau()).exp();
                qslerp(v, real, a)
            }
            // Primer cuadro, salto de tiempo o cuadro repetido: empezar desde la cámara real.
            Some((t0, v)) if t == t0 => v,
            _ => real,
        };
        // Que el recorte no se salga de la imagen: acercar la cámara virtual a la real lo justo.
        let virt = if self.fits(g, real, virt, crop) {
            virt
        } else {
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..14 {
                let mid = (lo + hi) / 2.0;
                if self.fits(g, real, qslerp(virt, real, mid), crop) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            qslerp(virt, real, hi)
        };
        self.virt = Some((t, virt));
        let h = homography(g, real, virt, crop);
        let mut out = [0f32; 9];
        for i in 0..3 {
            for j in 0..3 {
                out[i * 3 + j] = h[i][j] as f32;
            }
        }
        Some(out)
    }

    fn fits(&self, g: &CamGeom, real: Quat, virt: Quat, crop: f64) -> bool {
        let h = homography(g, real, virt, crop);
        let e = 1e-4;
        [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0), (0.5, 0.0), (0.5, 1.0), (0.0, 0.5), (1.0, 0.5)]
            .iter()
            .all(|&(u, v)| {
                let p = mapply(&h, [u, v, 1.0]);
                if p[2] <= 0.0 {
                    return false;
                }
                let (x, y) = (p[0] / p[2], p[1] / p[2]);
                (-e..=1.0 + e).contains(&x) && (-e..=1.0 + e).contains(&y)
            })
    }
}

/// Homografía (normalizada) salida → cuadro real, para la cámara real y la virtual.
pub fn homography(g: &CamGeom, real: Quat, virt: Quat, crop: f64) -> M3 {
    let (cx, cy) = (g.w / 2.0, g.h / 2.0);
    let k: M3 = [[g.f, 0.0, cx], [0.0, g.f, cy], [0.0, 0.0, 1.0]];
    let kinv: M3 = [[1.0 / g.f, 0.0, -cx / g.f], [0.0, 1.0 / g.f, -cy / g.f], [0.0, 0.0, 1.0]];
    // Dirección vista por la cámara real = C · R_real⁻¹ · R_virt · Cᵀ · (dirección virtual).
    let rel = qmat(qmul(qconj(real), virt));
    let c = &g.dev_to_cam;
    let m = mmul(&mmul(c, &rel), &mtrans(c));
    let s: M3 = [[g.w, 0.0, 0.0], [0.0, g.h, 0.0], [0.0, 0.0, 1.0]];
    let sinv: M3 = [[1.0 / g.w, 0.0, 0.0], [0.0, 1.0 / g.h, 0.0], [0.0, 0.0, 1.0]];
    let ic = 1.0 / crop;
    let a: M3 = [[ic, 0.0, cx * (1.0 - ic)], [0.0, ic, cy * (1.0 - ic)], [0.0, 0.0, 1.0]];
    mmul(&mmul(&mmul(&mmul(&sinv, &k), &m), &mmul(&kinv, &a)), &s)
}

/// Compone dos homografías en filas (primero `b`, luego `a`): a·b.
pub fn compose(a: &[f32; 9], b: &[f32; 9]) -> [f32; 9] {
    let mut r = [0f32; 9];
    for i in 0..3 {
        for j in 0..3 {
            r[i * 3 + j] = (0..3).map(|k| a[i * 3 + k] * b[k * 3 + j]).sum();
        }
    }
    r
}

/// Inversa de una homografía en filas (para pruebas y para ubicar puntos).
pub fn invert(h: &[f32; 9]) -> Option<[f32; 9]> {
    let m: M3 = [
        [h[0] as f64, h[1] as f64, h[2] as f64],
        [h[3] as f64, h[4] as f64, h[5] as f64],
        [h[6] as f64, h[7] as f64, h[8] as f64],
    ];
    let i = minv(&m)?;
    let mut out = [0f32; 9];
    for r in 0..3 {
        for c in 0..3 {
            out[r * 3 + c] = i[r][c] as f32;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geom() -> CamGeom {
        CamGeom { w: 1920.0, h: 1080.0, f: 1500.0, dev_to_cam: back_camera_axes(90) }
    }

    /// Dónde cae en el cuadro real (normalizado) una dirección del mundo.
    fn project(g: &CamGeom, real: Quat, d_world: [f64; 3]) -> (f64, f64) {
        let d_dev = mapply(&qmat(qconj(real)), d_world);
        let c = mapply(&g.dev_to_cam, d_dev);
        ((g.f * c[0] / c[2] + g.w / 2.0) / g.w, (g.f * c[1] / c[2] + g.h / 2.0) / g.h)
    }

    fn apply(h: &[f32; 9], p: (f64, f64)) -> (f64, f64) {
        let q = [
            h[0] as f64 * p.0 + h[1] as f64 * p.1 + h[2] as f64,
            h[3] as f64 * p.0 + h[4] as f64 * p.1 + h[5] as f64,
            h[6] as f64 * p.0 + h[7] as f64 * p.1 + h[8] as f64,
        ];
        (q[0] / q[2], q[1] / q[2])
    }

    #[test]
    fn camera_axes_match_physics() {
        // Celular vertical, cámara trasera con sensor a 90°: girarlo hacia la izquierda (eje y,
        // regla de la mano derecha) hace que lo que estaba al centro se vea a la derecha en
        // pantalla, que en el sensor es hacia arriba (y menor).
        let g = geom();
        let ahead = [0.0, 0.0, -1.0];
        let (x0, y0) = project(&g, IDENTITY, ahead);
        let (x1, y1) = project(&g, qaxis([0.0, 1.0, 0.0], 0.02), ahead);
        assert!((x0 - 0.5).abs() < 1e-9 && (y0 - 0.5).abs() < 1e-9);
        assert!((x1 - x0).abs() < 1e-6, "x {x0} → {x1}");
        assert!(y1 < y0, "y {y0} → {y1}");
        // Inclinar hacia arriba (eje x): la escena baja en pantalla → en el sensor, hacia x mayor.
        let (x2, _) = project(&g, qaxis([1.0, 0.0, 0.0], 0.02), ahead);
        assert!(x2 > x0, "x {x0} → {x2}");
    }

    #[test]
    fn gyro_integration_recovers_rotation() {
        let mut log = GyroLog::default();
        // 1 s girando a 0.3 rad/s alrededor de z, a 200 Hz.
        for i in 0..=200 {
            log.push(i * 5_000_000, [0.0, 0.0, 0.3]);
        }
        let q = log.at(1_000_000_000).unwrap();
        let expected = qaxis([0.0, 0.0, 1.0], 0.3);
        assert!(qangle(q, expected) < 1e-3, "{}", qangle(q, expected));
        let half = log.at(500_000_000).unwrap();
        assert!(qangle(half, qaxis([0.0, 0.0, 1.0], 0.15)) < 1e-3);
    }

    /// Temblor de mano: varias frecuencias en los tres ejes.
    fn shake(t: f64) -> [f64; 3] {
        [
            0.010 * (t * 2.0 * std::f64::consts::PI * 3.1).sin() + 0.004 * (t * 37.0).sin(),
            0.012 * (t * 2.0 * std::f64::consts::PI * 2.3).cos() + 0.003 * (t * 51.0).sin(),
            0.006 * (t * 2.0 * std::f64::consts::PI * 1.7).sin(),
        ]
    }

    fn run(style: Style) -> (f64, f64, bool) {
        let g = geom();
        let mut log = GyroLog::default();
        // Ángulos del temblor → velocidades (derivada numérica) para el giroscopio.
        let dt = 0.005;
        let mut prev = shake(0.0);
        let mut prev_w = [0.0; 3];
        let mut true_q = IDENTITY;
        let mut truth = vec![(0i64, IDENTITY)];
        log.push(0, [0.0, 0.0, 0.0]);
        for i in 1..=560 {
            let t = i as f64 * dt;
            let a = shake(t);
            let w = [(a[0] - prev[0]) / dt, (a[1] - prev[1]) / dt, (a[2] - prev[2]) / dt];
            prev = a;
            // Misma integración (punto medio) que el registro, con las lecturas en f32.
            let wf = [w[0] as f32 as f64, w[1] as f32 as f64, w[2] as f32 as f64];
            let wm = [(prev_w[0] + wf[0]) / 2.0, (prev_w[1] + wf[1]) / 2.0, (prev_w[2] + wf[2]) / 2.0];
            prev_w = wf;
            true_q = qnorm(qmul(true_q, qexp([wm[0] * dt, wm[1] * dt, wm[2] * dt])));
            let ts = (t * 1e9) as i64;
            truth.push((ts, true_q));
            log.push(ts, [w[0] as f32, w[1] as f32, w[2] as f32]);
        }
        let mut st = Stabilizer::default();
        let world = [0.05, -0.03, -1.0];
        let (mut raw, mut out) = (Vec::new(), Vec::new());
        let mut inside = true;
        for (ts, q) in truth.iter().step_by(7).skip(10) {
            let h = st.frame(&log, *ts, &g, style).unwrap();
            let p_real = project(&g, *q, world);
            let p_out = apply(&invert(&h).unwrap(), p_real);
            raw.push(p_real);
            out.push(p_out);
            for c in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let s = apply(&h, c);
                inside &= (-1e-3..=1.001).contains(&s.0) && (-1e-3..=1.001).contains(&s.1);
            }
        }
        let jitter = |v: &[(f64, f64)]| {
            // Movimiento cuadro a cuadro (en píxeles de 1920).
            v.windows(2)
                .map(|w| (((w[1].0 - w[0].0) * 1920.0).powi(2) + ((w[1].1 - w[0].1) * 1080.0).powi(2)).sqrt())
                .sum::<f64>()
                / (v.len() - 1) as f64
        };
        (jitter(&raw), jitter(&out), inside)
    }

    #[test]
    fn smooth_mode_removes_most_shake() {
        let (raw, out, inside) = run(Style::Smooth);
        assert!(inside, "el recorte se salió de la imagen");
        println!("suave: {raw:.2} → {out:.3} px");
        assert!(out < raw * 0.35, "sin estabilizar {raw:.2} px, estabilizado {out:.2} px");
    }

    #[test]
    fn locked_mode_holds_still() {
        let (raw, out, inside) = run(Style::Locked);
        assert!(inside);
        println!("bloqueado: {raw:.2} → {out:.3} px");
        assert!(out < raw * 0.05, "sin estabilizar {raw:.2} px, estabilizado {out:.2} px");
    }

    #[test]
    fn big_turn_stays_inside_the_frame() {
        // Un paneo grande (40°): la cámara virtual debe seguirlo sin salirse del cuadro.
        let g = geom();
        let mut log = GyroLog::default();
        for i in 0..=400 {
            log.push(i * 5_000_000, [0.0, 0.35, 0.05]);
        }
        let mut st = Stabilizer::default();
        for i in (0..=400).step_by(6) {
            let h = st.frame(&log, i * 5_000_000, &g, Style::Locked).unwrap();
            for c in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let s = apply(&h, c);
                assert!((-1e-3..=1.001).contains(&s.0) && (-1e-3..=1.001).contains(&s.1), "{s:?}");
            }
        }
    }

    #[test]
    fn no_motion_is_a_centered_crop() {
        let g = geom();
        let mut log = GyroLog::default();
        for i in 0..50 {
            log.push(i * 5_000_000, [0.0, 0.0, 0.0]);
        }
        let mut st = Stabilizer::default();
        let h = st.frame(&log, 100_000_000, &g, Style::Smooth).unwrap();
        let c = Style::Smooth.crop();
        let (x0, y0) = apply(&h, (0.0, 0.0));
        let (x1, y1) = apply(&h, (1.0, 1.0));
        let m = (1.0 - 1.0 / c) / 2.0;
        assert!(
            (x0 - m).abs() < 1e-4
                && (y0 - m).abs() < 1e-4
                && (x1 - (1.0 - m)).abs() < 1e-4
                && (y1 - (1.0 - m)).abs() < 1e-4
        );
    }

    #[test]
    fn focal_from_sensor() {
        // 16:9 de un sensor 4:3: cubre todo el ancho.
        let f = focal_px(6.0, 9.6, 4000.0, 4000.0, 3000.0, 1920.0, 1080.0, 1.0);
        assert!((f - 1200.0).abs() < 1e-6);
        // Con 2× de zoom, el doble.
        let f2 = focal_px(6.0, 9.6, 4000.0, 4000.0, 3000.0, 1920.0, 1080.0, 2.0);
        assert!((f2 - 2400.0).abs() < 1e-6);
    }
}
