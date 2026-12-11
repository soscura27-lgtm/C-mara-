//! Estabilizador por imagen: mide cuánto se movió la escena entre un cuadro y el siguiente
//! (correlación de fase, con precisión de fracción de píxel) y suaviza ese camino.
//!
//! El giroscopio solo ve giros; de cerca (insectos, macro) casi todo el temblor es el celular
//! moviéndose de lado, que solo se ve en la imagen. Por eso el desplazamiento sale de la imagen
//! y el giro sobre el eje de la lente (inclinar el horizonte) sale del giroscopio. Si la imagen
//! no tiene textura (pared lisa, cielo), se usa el desplazamiento que predice el giroscopio.
//!
//! Rust puro: se prueba en la PC.

use crate::stab::{CamGeom, Quat, homography};

#[derive(Clone, Copy, Debug)]
struct C {
    re: f32,
    im: f32,
}

impl C {
    fn mul(self, o: C) -> C {
        C { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
    fn conj(self) -> C {
        C { re: self.re, im: -self.im }
    }
}

/// FFT compleja de largo potencia de 2 (en el lugar). `inverse` sin normalizar.
fn fft(a: &mut [C], inverse: bool) {
    let n = a.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = 2.0 * std::f64::consts::PI / len as f64 * if inverse { 1.0 } else { -1.0 };
        let (ws, wc) = ang.sin_cos();
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f64, 0.0f64);
            for k in 0..len / 2 {
                let w = C { re: cr as f32, im: ci as f32 };
                let u = a[start + k];
                let v = a[start + k + len / 2].mul(w);
                a[start + k] = C { re: u.re + v.re, im: u.im + v.im };
                a[start + k + len / 2] = C { re: u.re - v.re, im: u.im - v.im };
                let nr = cr * wc - ci * ws;
                ci = cr * ws + ci * wc;
                cr = nr;
            }
        }
        len <<= 1;
    }
}

fn fft2(data: &mut [C], w: usize, h: usize, inverse: bool) {
    for row in data.chunks_mut(w) {
        fft(row, inverse);
    }
    let mut col = vec![C { re: 0.0, im: 0.0 }; h];
    for x in 0..w {
        for y in 0..h {
            col[y] = data[y * w + x];
        }
        fft(&mut col, inverse);
        for y in 0..h {
            data[y * w + x] = col[y];
        }
    }
}

/// Mide el desplazamiento de la escena entre cuadros consecutivos (imagen chica en grises).
pub struct PhaseCorr {
    w: usize,
    h: usize,
    window: Vec<f32>,
    prev: Option<Vec<C>>,
}

/// Movimiento del contenido de un cuadro al siguiente.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    /// Desplazamiento en píxeles del cuadro de salida.
    pub dx: f64,
    pub dy: f64,
    /// Giro (radianes) alrededor del centro.
    pub rot: f64,
}

impl PhaseCorr {
    /// `w` y `h`: potencias de 2 (el tamaño de la ventana de análisis).
    pub fn new(w: usize, h: usize) -> PhaseCorr {
        assert!(w.is_power_of_two() && h.is_power_of_two());
        let hann = |i: usize, n: usize| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos();
        let mut window = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                window[y * w + x] = hann(x, w) * hann(y, h);
            }
        }
        PhaseCorr { w, h, window, prev: None }
    }

    pub fn reset(&mut self) {
        self.prev = None;
    }

    /// Agrega un cuadro (luz 0..255, `src_w`×`src_h`, se usa el centro). Regresa cuánto se movió
    /// el contenido respecto al anterior (en píxeles de la imagen chica) y qué tan seguro es (0..1).
    pub fn push(&mut self, luma: &[f32], src_w: usize, src_h: usize) -> Option<(f64, f64, f64)> {
        let (w, h) = (self.w, self.h);
        if src_w < w || src_h < h || luma.len() < src_w * src_h {
            return None;
        }
        let (ox, oy) = ((src_w - w) / 2, (src_h - h) / 2);
        let mut mean = 0.0f32;
        for y in 0..h {
            for x in 0..w {
                mean += luma[(y + oy) * src_w + x + ox];
            }
        }
        mean /= (w * h) as f32;
        let mut cur: Vec<C> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                C { re: (luma[(y + oy) * src_w + x + ox] - mean) * self.window[i], im: 0.0 }
            })
            .collect();
        fft2(&mut cur, w, h, false);
        let res = self.prev.as_ref().map(|prev| {
            // Espectro cruzado normalizado: su transformada inversa tiene un pico en el desplazamiento.
            let mut r: Vec<C> = cur
                .iter()
                .zip(prev)
                .map(|(a, b)| {
                    let p = a.mul(b.conj());
                    let m = (p.re * p.re + p.im * p.im).sqrt() + 1e-6;
                    C { re: p.re / m, im: p.im / m }
                })
                .collect();
            fft2(&mut r, w, h, true);
            let n = (w * h) as f32;
            let val = |x: i64, y: i64| -> f64 {
                let xx = x.rem_euclid(w as i64) as usize;
                let yy = y.rem_euclid(h as i64) as usize;
                (r[yy * w + xx].re / n) as f64
            };
            let (mut bx, mut by, mut best) = (0i64, 0i64, f64::MIN);
            for y in 0..h as i64 {
                for x in 0..w as i64 {
                    let v = val(x, y);
                    if v > best {
                        best = v;
                        bx = x;
                        by = y;
                    }
                }
            }
            // Fracción de píxel: parábola por los vecinos.
            let sub = |m: f64, c: f64, p: f64| {
                let d = m - 2.0 * c + p;
                if d.abs() < 1e-12 { 0.0 } else { (0.5 * (m - p) / d).clamp(-0.5, 0.5) }
            };
            let fx = sub(val(bx - 1, by), best, val(bx + 1, by));
            let fy = sub(val(bx, by - 1), best, val(bx, by + 1));
            let mut dx = bx as f64 + fx;
            let mut dy = by as f64 + fy;
            if dx > w as f64 / 2.0 {
                dx -= w as f64;
            }
            if dy > h as f64 / 2.0 {
                dy -= h as f64;
            }
            (dx, dy, best.clamp(0.0, 1.0))
        });
        self.prev = Some(cur);
        res
    }
}

/// Movimiento que predice el giroscopio entre dos cuadros (orientaciones `prev` y `cur`): cuánto
/// se mueve el centro de la imagen y cuánto gira alrededor de él (en píxeles del cuadro).
pub fn gyro_motion(g: &CamGeom, prev: Quat, cur: Quat) -> Motion {
    // La homografía lleva coordenadas del cuadro anterior a las del actual.
    let hm = homography(g, cur, prev, 1.0);
    let map = |u: f64, v: f64| {
        let p = [
            hm[0][0] * u + hm[0][1] * v + hm[0][2],
            hm[1][0] * u + hm[1][1] * v + hm[1][2],
            hm[2][0] * u + hm[2][1] * v + hm[2][2],
        ];
        // Esta homografía va de salida a fuente: el contenido que estaba en (u, v) en el cuadro
        // anterior ahora está en el punto calculado.
        (p[0] / p[2] * g.w, p[1] / p[2] * g.h)
    };
    let (cx, cy) = map(0.5, 0.5);
    let (rx, ry) = map(0.6, 0.5);
    let a0 = 0.0f64; // el vector (0.1·w, 0) del cuadro anterior apunta a la derecha
    let a1 = (ry - cy).atan2(rx - cx);
    Motion { dx: cx - g.w * 0.5, dy: cy - g.h * 0.5, rot: a1 - a0 }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Smooth,
    Locked,
}

impl Mode {
    pub fn crop(self) -> f64 {
        match self {
            Mode::Smooth => 1.2,
            Mode::Locked => 1.35,
        }
    }
}

/// Suavizado del modo Súper estable, elegidos midiendo videos reales con temblor de mano (de
/// cerca, a un insecto): seguir la velocidad del paneo no ayudó (seguía también el vaivén de la
/// mano), y lo que más ayuda es tener margen de recorte.
const SMOOTH_TAU: f64 = 0.7;
const SMOOTH_TAU_V: f64 = 0.0;
const SMOOTH_SOFT: f64 = 0.5;

/// Camino de la cámara (desplazamiento y giro acumulados) y su versión suave.
///
/// La versión suave sigue la velocidad del paneo (así no se queda atrás cuando mueves el celular
/// a propósito) y se acerca más rápido al camino real cuando se acaba el margen del recorte,
/// para que no haya saltos al llegar a la orilla.
#[derive(Default)]
pub struct PathStab {
    t: (f64, f64),
    r: f64,
    s: (f64, f64),
    rs: f64,
    v: (f64, f64),
    started: bool,
    /// Ajustes (para pruebas): segundos de suavizado, segundos de la velocidad (0 = sin seguir
    /// la velocidad) y desde qué fracción del margen se empieza a acercar a lo real.
    pub tune: Option<(f64, f64, f64)>,
}

impl PathStab {
    pub fn reset(&mut self) {
        let tune = self.tune;
        *self = PathStab { tune, ..PathStab::default() };
    }

    /// Agrega el movimiento de un cuadro (`dt` segundos después del anterior) y regresa la
    /// homografía normalizada (salida → cuadro de la cámara) para un cuadro de `w`×`h`.
    pub fn update(&mut self, m: Motion, dt: f64, w: f64, h: f64, mode: Mode) -> [f32; 9] {
        self.update_crop(m, dt, w, h, mode, mode.crop())
    }

    /// Igual, con un recorte dado (más recorte = más margen; el zoom digital propio lo usa).
    pub fn update_crop(&mut self, m: Motion, dt: f64, w: f64, h: f64, mode: Mode, crop: f64) -> [f32; 9] {
        self.t.0 += m.dx;
        self.t.1 += m.dy;
        self.r += m.rot;
        let crop = crop.max(1.0);
        if !self.started || dt <= 0.0 {
            self.started = true;
            self.s = self.t;
            self.rs = self.r;
            self.v = (0.0, 0.0);
            return matrix(self.corr(), w, h, crop);
        }
        let dt = dt.min(0.2);
        let (tau, tau_v, start) = match (self.tune, mode) {
            (Some(t), Mode::Smooth) => t,
            (_, Mode::Smooth) => (SMOOTH_TAU, SMOOTH_TAU_V, SMOOTH_SOFT),
            (_, Mode::Locked) => (f64::INFINITY, 0.0, 0.8),
        };
        if tau_v > 0.0 {
            // Velocidad del paneo para que lo suave avance con él.
            let k = 1.0 - (-dt / tau_v).exp();
            self.v.0 += (m.dx / dt - self.v.0) * k;
            self.v.1 += (m.dy / dt - self.v.1) * k;
            self.s.0 += self.v.0 * dt;
            self.s.1 += self.v.1 * dt;
        }
        let a = 1.0 - (-dt / tau).exp();
        // Margen que queda: cuanto más cerca de la orilla, más rápido se acerca a lo real.
        let (mx, my) = ((w - w / crop) / 2.0, (h - h / crop) / 2.0);
        let ratio = ((self.t.0 - self.s.0).abs() / mx).max((self.t.1 - self.s.1).abs() / my);
        let soft = {
            let x = ((ratio - start) / (1.0 - start)).clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x) * 0.35
        };
        let pull = 1.0 - (1.0 - a) * (1.0 - soft);
        self.s.0 += (self.t.0 - self.s.0) * pull;
        self.s.1 += (self.t.1 - self.s.1) * pull;
        self.rs += (self.r - self.rs) * a.max(soft);
        // Límite duro: el recorte nunca se sale del cuadro.
        if !fits(self.corr(), w, h, crop) {
            let (s0, rs0) = (self.s, self.rs);
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..16 {
                let mid = (lo + hi) / 2.0;
                let c = (
                    self.t.0 - (s0.0 + (self.t.0 - s0.0) * mid),
                    self.t.1 - (s0.1 + (self.t.1 - s0.1) * mid),
                    self.r - (rs0 + (self.r - rs0) * mid),
                );
                if fits(c, w, h, crop) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            self.s = (s0.0 + (self.t.0 - s0.0) * hi, s0.1 + (self.t.1 - s0.1) * hi);
            self.rs = rs0 + (self.r - rs0) * hi;
        }
        matrix(self.corr(), w, h, crop)
    }

    /// Corrección actual: (desplazamiento x, y, giro).
    fn corr(&self) -> (f64, f64, f64) {
        (self.t.0 - self.s.0, self.t.1 - self.s.1, self.r - self.rs)
    }
}

/// Matriz en píxeles: fuente = c + Giro(φ)·(p − c)/recorte + Δ.
fn pixel_matrix(c: (f64, f64, f64), w: f64, h: f64, crop: f64) -> [[f64; 3]; 3] {
    let (dx, dy, phi) = c;
    let (s, co) = phi.sin_cos();
    let (a, b, cc, d) = (co / crop, -s / crop, s / crop, co / crop);
    let (cx, cy) = (w / 2.0, h / 2.0);
    [[a, b, cx + dx - (a * cx + b * cy)], [cc, d, cy + dy - (cc * cx + d * cy)], [0.0, 0.0, 1.0]]
}

fn fits(c: (f64, f64, f64), w: f64, h: f64, crop: f64) -> bool {
    let m = pixel_matrix(c, w, h, crop);
    let e = 1e-6;
    [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].iter().all(|&(x, y)| {
        let sx = m[0][0] * x + m[0][1] * y + m[0][2];
        let sy = m[1][0] * x + m[1][1] * y + m[1][2];
        (-e..=w + e).contains(&sx) && (-e..=h + e).contains(&sy)
    })
}

/// Homografía normalizada (0..1) en filas.
fn matrix(c: (f64, f64, f64), w: f64, h: f64, crop: f64) -> [f32; 9] {
    let m = pixel_matrix(c, w, h, crop);
    // S⁻¹ · M · S con S = diag(w, h, 1).
    [
        m[0][0] as f32,
        (m[0][1] * h / w) as f32,
        (m[0][2] / w) as f32,
        (m[1][0] * w / h) as f32,
        m[1][1] as f32,
        (m[1][2] / h) as f32,
        0.0,
        0.0,
        1.0,
    ]
}

/// Solo el recorte centrado (mientras no hay datos).
pub fn crop_only(mode: Mode) -> [f32; 9] {
    matrix((0.0, 0.0, 0.0), 1.0, 1.0, mode.crop())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stab::{IDENTITY, back_camera_axes, qaxis};

    /// Textura de prueba (como una pared con manchas: ruido suavizado, sin patrones que se
    /// repitan), desplazada (sx, sy) píxeles con interpolación bilineal.
    fn texture(w: usize, h: usize, sx: f64, sy: f64) -> Vec<f32> {
        let (bw, bh) = (w + 40, h + 40);
        let mut seed = 7u32;
        let mut noise: Vec<f64> = (0..bw * bh)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                ((seed >> 8) % 1000) as f64 / 1000.0
            })
            .collect();
        // Dos pasadas de caja 3×3: manchas suaves.
        for _ in 0..2 {
            let src = noise.clone();
            for y in 1..bh - 1 {
                for x in 1..bw - 1 {
                    let mut acc = 0.0;
                    for dy in 0..3 {
                        for dx in 0..3 {
                            acc += src[(y + dy - 1) * bw + x + dx - 1];
                        }
                    }
                    noise[y * bw + x] = acc / 9.0;
                }
            }
        }
        let at = |x: f64, y: f64| -> f64 {
            let (x0, y0) = (x.floor() as usize, y.floor() as usize);
            let (fx, fy) = (x - x0 as f64, y - y0 as f64);
            let p = |xx: usize, yy: usize| noise[yy * bw + xx];
            p(x0, y0) * (1.0 - fx) * (1.0 - fy)
                + p(x0 + 1, y0) * fx * (1.0 - fy)
                + p(x0, y0 + 1) * (1.0 - fx) * fy
                + p(x0 + 1, y0 + 1) * fx * fy
        };
        let mut v = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                // El contenido se movió +s: en (x, y) está lo que antes estaba en (x − s, y − s).
                v[y * w + x] = (60.0 + 140.0 * at(x as f64 + 20.0 - sx, y as f64 + 20.0 - sy)) as f32;
            }
        }
        v
    }

    #[test]
    fn fft_roundtrip() {
        let mut a: Vec<C> = (0..16).map(|i| C { re: (i as f32 * 0.7).sin(), im: 0.0 }).collect();
        let orig = a.clone();
        fft(&mut a, false);
        fft(&mut a, true);
        for (x, y) in a.iter().zip(&orig) {
            assert!((x.re / 16.0 - y.re).abs() < 1e-4 && (x.im / 16.0).abs() < 1e-4);
        }
    }

    #[test]
    fn measures_subpixel_shift() {
        let (w, h) = (256, 144);
        let mut pc = PhaseCorr::new(256, 128);
        assert!(pc.push(&texture(w, h, 0.0, 0.0), w, h).is_none());
        for &(sx, sy) in &[(3.4, -1.7), (-9.2, 5.5), (0.6, 0.3)] {
            pc.reset();
            pc.push(&texture(w, h, 0.0, 0.0), w, h);
            let (dx, dy, conf) = pc.push(&texture(w, h, sx, sy), w, h).unwrap();
            assert!(
                (dx - sx).abs() < 0.35 && (dy - sy).abs() < 0.35,
                "medido ({dx:.2}, {dy:.2}) esperado ({sx}, {sy})"
            );
            assert!(conf > 0.2, "confianza {conf}");
        }
    }

    #[test]
    fn flat_image_has_low_confidence() {
        let (w, h) = (256, 144);
        let mut pc = PhaseCorr::new(256, 128);
        let flat = |seed: u32| -> Vec<f32> {
            let mut s = seed;
            (0..w * h)
                .map(|_| {
                    s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    120.0 + ((s >> 16) % 5) as f32
                })
                .collect()
        };
        pc.push(&flat(1), w, h);
        let (_, _, conf) = pc.push(&flat(2), w, h).unwrap();
        assert!(conf < 0.1, "confianza {conf}");
    }

    #[test]
    fn gyro_motion_matches_projection() {
        let g = CamGeom { w: 1920.0, h: 1080.0, f: 1500.0, dev_to_cam: back_camera_axes(90) };
        // Girar alrededor del eje y del celular: el centro se mueve hacia y menor en el sensor.
        let m = gyro_motion(&g, IDENTITY, qaxis([0.0, 1.0, 0.0], 0.01));
        assert!(m.dy < -10.0 && m.dx.abs() < 0.5 && m.rot.abs() < 1e-3, "{m:?}");
        // Girar alrededor del eje de la lente (z del celular): solo giro de la imagen.
        let r = gyro_motion(&g, IDENTITY, qaxis([0.0, 0.0, 1.0], 0.02));
        assert!(r.dx.abs() < 0.5 && r.dy.abs() < 0.5 && (r.rot.abs() - 0.02).abs() < 1e-3, "{r:?}");
    }

    /// Camino tembloroso: temblor rápido + paneo lento.
    fn shaky(i: usize) -> (f64, f64, f64) {
        let t = i as f64 / 30.0;
        (
            40.0 * t + 12.0 * (t * 2.0 * std::f64::consts::PI * 4.0).sin() + 6.0 * (t * 23.0).sin(),
            9.0 * (t * 2.0 * std::f64::consts::PI * 3.0).cos() + 4.0 * (t * 31.0).sin(),
            0.006 * (t * 2.0 * std::f64::consts::PI * 2.0).sin(),
        )
    }

    fn run(mode: Mode) -> (f64, f64) {
        let (w, h) = (1920.0, 1080.0);
        let mut ps = PathStab::default();
        let mut prev = shaky(0);
        let (mut raw, mut out) = (Vec::new(), Vec::new());
        for i in 1..240 {
            let p = shaky(i);
            let m = Motion { dx: p.0 - prev.0, dy: p.1 - prev.1, rot: p.2 - prev.2 };
            prev = p;
            let hm = ps.update(m, 1.0 / 30.0, w, h, mode);
            // Un punto fijo de la escena: en el cuadro real está en el centro + camino.
            let sx = (w / 2.0 + p.0) / w;
            let sy = (h / 2.0 + p.1) / h;
            // ¿Dónde se ve en la salida? Resolver H · salida = fuente (afín 2×2).
            let (a, b, c, d) = (hm[0] as f64, hm[1] as f64, hm[3] as f64, hm[4] as f64);
            let (tx, ty) = (sx - hm[2] as f64, sy - hm[5] as f64);
            let det = a * d - b * c;
            let (ox, oy) = ((d * tx - b * ty) / det, (-c * tx + a * ty) / det);
            raw.push((p.0, p.1));
            out.push((ox * w, oy * h));
            for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let s = (a * u + b * v + hm[2] as f64, c * u + d * v + hm[5] as f64);
                assert!(
                    (-1e-4..=1.0001).contains(&s.0) && (-1e-4..=1.0001).contains(&s.1),
                    "esquina fuera {s:?}"
                );
            }
        }
        let jitter = |v: &[(f64, f64)]| {
            // Aceleración cuadro a cuadro (quita el paneo, deja el temblor).
            v.windows(3)
                .map(|w| {
                    let ax = w[2].0 - 2.0 * w[1].0 + w[0].0;
                    let ay = w[2].1 - 2.0 * w[1].1 + w[0].1;
                    (ax * ax + ay * ay).sqrt()
                })
                .sum::<f64>()
                / (v.len() - 2) as f64
        };
        (jitter(&raw), jitter(&out))
    }

    #[test]
    fn smooth_path_removes_shake_and_stays_inside() {
        let (raw, out) = run(Mode::Smooth);
        println!("suave: temblor {raw:.2} → {out:.2} px");
        assert!(out < raw * 0.35, "{raw:.2} → {out:.2}");
    }

    #[test]
    fn locked_path_holds_and_stays_inside() {
        let (raw, out) = run(Mode::Locked);
        println!("fijo: temblor {raw:.2} → {out:.2} px");
        assert!(out < raw * 0.6, "{raw:.2} → {out:.2}");
    }
}

/// Prueba con video real (se corre a mano): `LENTE_FRAMES=archivo.raw LENTE_OUT=salida.txt
/// cargo test --release vstab::real -- --ignored`. El archivo tiene cuadros de 256×144 en grises.
#[cfg(test)]
mod real {
    use super::*;

    #[test]
    #[ignore]
    fn real_video() {
        let Ok(path) = std::env::var("LENTE_FRAMES") else { return };
        let out = std::env::var("LENTE_OUT").unwrap_or_else(|_| "/tmp/h.txt".into());
        let mode =
            if std::env::var("LENTE_MODE").as_deref() == Ok("fijo") { Mode::Locked } else { Mode::Smooth };
        let data = std::fs::read(path).unwrap();
        let (w, h) = (256usize, 144usize);
        let mut pc = PhaseCorr::new(256, 128);
        let mut ps = PathStab::default();
        if let Ok(t) = std::env::var("LENTE_TUNE") {
            let v: Vec<f64> = t.split(',').map(|x| x.parse().unwrap()).collect();
            ps.tune = Some((v[0], v[1], v[2]));
        }
        let mut lines = Vec::new();
        for (i, f) in data.chunks_exact(w * h).enumerate() {
            let luma: Vec<f32> = f.iter().map(|v| *v as f32).collect();
            let m = pc.push(&luma, w, h);
            let scale = 1920.0 / w as f64;
            let motion = match m {
                Some((dx, dy, conf)) if conf > 0.08 => Motion { dx: dx * scale, dy: dy * scale, rot: 0.0 },
                _ => Motion::default(),
            };
            let crop = std::env::var("LENTE_CROP").ok().and_then(|c| c.parse().ok()).unwrap_or(mode.crop());
            let hm =
                ps.update_crop(motion, if i == 0 { 0.0 } else { 1.0 / 30.0 }, 1920.0, 1080.0, mode, crop);
            let (mdx, mdy, conf) = m.unwrap_or((0.0, 0.0, 0.0));
            lines.push(format!(
                "{} {} {} {} {} {} {:.3} {:.2} {:.2}",
                hm[0],
                hm[1],
                hm[2],
                hm[3],
                hm[4],
                hm[5],
                conf,
                mdx * scale,
                mdy * scale
            ));
        }
        std::fs::write(out, lines.join("\n")).unwrap();
    }
}
