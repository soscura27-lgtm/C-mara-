//! Procesamiento de fotos por apilado (noche, atardecer y luna).
//!
//! Idea (parecida a la "fotografía computacional" de los celulares):
//! 1. Se toman varias fotos YUV seguidas con la misma exposición.
//! 2. De las primeras se elige la más nítida como referencia (la primera suele salir movida por el
//!    dedo en el botón).
//! 3. Cada foto se alinea con la referencia buscando el desplazamiento por niveles (1/16, 1/4 y
//!    tamaño completo).
//! 4. Se promedian con peso robusto: si un píxel cambia demasiado respecto a la referencia (alguien
//!    caminó, una rama se movió) casi no cuenta, así no salen fantasmas.
//! 5. Al final: menos ruido de color, enfoque suave y una curva de tonos según la escena.
//!
//! Todo es Rust puro y usa todos los núcleos con rayon; no depende de Android para poder probarlo.

use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipe {
    Night,
    Sunset,
    Moon,
    Plain,
    /// Auto con HDR: protege luces y rescata sombras.
    Hdr,
    /// Objetos de cerca: detalle y textura.
    Macro,
    /// Plantas: verdes y amarillos más vivos, textura de hojas.
    Plants,
    /// Bajo el agua: recupera el rojo y quita la neblina azul.
    Underwater,
}

impl Recipe {
    fn sharpen(self) -> (usize, f32) {
        match self {
            Recipe::Night => (1, 0.45),
            Recipe::Sunset => (1, 0.30),
            Recipe::Moon => (2, 1.10),
            Recipe::Plain | Recipe::Hdr => (1, 0.25),
            Recipe::Macro => (1, 0.55),
            Recipe::Plants => (1, 0.45),
            Recipe::Underwater => (1, 0.35),
        }
    }
    /// Contraste local ("claridad"): radio grande y poca cantidad.
    fn clarity(self) -> Option<(usize, f32)> {
        match self {
            Recipe::Plants => Some((10, 0.22)),
            Recipe::Macro => Some((8, 0.14)),
            Recipe::Underwater => Some((12, 0.25)),
            Recipe::Hdr => Some((14, 0.10)),
            _ => None,
        }
    }
    fn saturation(self) -> f32 {
        match self {
            // El procesador de la cámara ya satura: aquí solo retoques pequeños.
            Recipe::Night => 1.0,
            Recipe::Sunset => 1.08,
            Recipe::Moon => 0.85,
            Recipe::Plain => 1.0,
            Recipe::Hdr => 1.0,
            Recipe::Macro => 0.97,
            Recipe::Plants => 1.0,
            Recipe::Underwater => 1.05,
        }
    }
    fn chroma_denoise(self) -> usize {
        match self {
            Recipe::Night | Recipe::Moon => 2,
            _ => 1,
        }
    }
    /// Curva de tonos en espacio 0..1 (ya con gamma).
    pub fn curve(self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let lift = |x: f32, k: f32| x * (1.0 + k) / (1.0 + k * x);
        let s_curve = |x: f32, a: f32| {
            let s = x * x * (3.0 - 2.0 * x);
            x + (s - x) * a
        };
        match self {
            Recipe::Night => {
                let b = 0.012;
                let x = ((x - b) / (1.0 - b)).max(0.0);
                lift(x, 1.3)
            }
            Recipe::Sunset => lift(x, 0.9),
            Recipe::Moon => {
                let b = 0.035;
                let x = ((x - b) / (1.0 - b)).clamp(0.0, 1.0);
                // Un poco de contraste en los medios para marcar los cráteres.
                s_curve(x, 0.35)
            }
            Recipe::Plain => x,
            Recipe::Hdr => lift(x, 0.6),
            Recipe::Macro => s_curve(x, 0.15),
            Recipe::Plants => s_curve(lift(x, 0.35), 0.15),
            Recipe::Underwater => s_curve(x, 0.10),
        }
    }
}

/// Imagen YUV 4:2:0 compacta (sin relleno de filas, U y V separados).
pub struct Yuv {
    pub w: usize,
    pub h: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

impl Yuv {
    /// Copia una imagen YUV_420_888 de Android con sus pasos de fila/píxel (NV12, NV21 o I420).
    #[allow(clippy::too_many_arguments)]
    pub fn from_planes(
        w: usize,
        h: usize,
        y: &[u8],
        y_stride: usize,
        u: &[u8],
        v: &[u8],
        uv_stride: usize,
        uv_pixel_stride: usize,
    ) -> Option<Yuv> {
        let (w, h) = (w & !1, h & !1);
        let (cw, ch) = (w / 2, h / 2);
        if w == 0
            || h == 0
            || y_stride < w
            || y.len() < y_stride * (h - 1) + w
            || uv_pixel_stride == 0
            || u.len() < uv_stride * (ch - 1) + (cw - 1) * uv_pixel_stride + 1
            || v.len() < uv_stride * (ch - 1) + (cw - 1) * uv_pixel_stride + 1
        {
            return None;
        }
        let mut out_y = vec![0u8; w * h];
        out_y.par_chunks_mut(w).enumerate().for_each(|(row, dst)| {
            dst.copy_from_slice(&y[row * y_stride..row * y_stride + w]);
        });
        let copy_c = |src: &[u8]| {
            let mut out = vec![0u8; cw * ch];
            out.par_chunks_mut(cw).enumerate().for_each(|(row, dst)| {
                let base = row * uv_stride;
                if uv_pixel_stride == 1 {
                    dst.copy_from_slice(&src[base..base + cw]);
                } else {
                    for (x, d) in dst.iter_mut().enumerate() {
                        *d = src[base + x * uv_pixel_stride];
                    }
                }
            });
            out
        };
        Some(Yuv { w, h, y: out_y, u: copy_c(u), v: copy_c(v) })
    }
}

/// Imagen RGBA de 8 bits por canal.
pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

/// Datos de cada toma, para mostrar y para las pruebas.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameStat {
    pub dx: i32,
    pub dy: i32,
    pub sharpness: f32,
    pub used_fraction: f32,
}

/// Imagen de 16 bits reducida (cada nivel promedia bloques de 4x4 del anterior).
struct Level {
    w: usize,
    h: usize,
    data: Vec<u16>,
}

fn downscale4_u8(src: &[u8], w: usize, h: usize) -> Level {
    let (lw, lh) = (w / 4, h / 4);
    let mut data = vec![0u16; lw * lh];
    data.par_chunks_mut(lw.max(1)).enumerate().for_each(|(oy, row)| {
        for (ox, d) in row.iter_mut().enumerate() {
            let mut s = 0u32;
            for ky in 0..4 {
                let base = (oy * 4 + ky) * w + ox * 4;
                s += src[base] as u32 + src[base + 1] as u32 + src[base + 2] as u32 + src[base + 3] as u32;
            }
            *d = s as u16; // 0..4080 (escala x16)
        }
    });
    Level { w: lw, h: lh, data }
}

fn downscale4_u16(src: &Level) -> Level {
    let (lw, lh) = (src.w / 4, src.h / 4);
    let mut data = vec![0u16; lw * lh];
    data.par_chunks_mut(lw.max(1)).enumerate().for_each(|(oy, row)| {
        for (ox, d) in row.iter_mut().enumerate() {
            let mut s = 0u32;
            for ky in 0..4 {
                let base = (oy * 4 + ky) * src.w + ox * 4;
                for kx in 0..4 {
                    s += src.data[base + kx] as u32;
                }
            }
            *d = (s / 16) as u16;
        }
    });
    Level { w: lw, h: lh, data }
}

/// Diferencia absoluta media entre `a(x, y)` y `b(x + dx, y + dy)` en la zona común,
/// dejando un borde y saltando de `step` en `step` píxeles.
#[allow(clippy::too_many_arguments)]
fn sad<T: Copy + Into<u32> + Sync>(
    a: &[T],
    b: &[T],
    w: usize,
    h: usize,
    dx: i32,
    dy: i32,
    border: usize,
    step: usize,
) -> f64 {
    let x0 = (border as i32).max(-dx).max(0) as usize;
    let x1 = ((w - border) as i32).min(w as i32 - dx) as usize;
    let y0 = (border as i32).max(-dy).max(0) as usize;
    let y1 = ((h - border) as i32).min(h as i32 - dy) as usize;
    if x1 <= x0 + step || y1 <= y0 + step {
        return f64::MAX;
    }
    let rows: Vec<usize> = (y0..y1).step_by(step).collect();
    let (sum, count) = rows
        .par_iter()
        .map(|&y| {
            let ra = &a[y * w..y * w + w];
            let yb = (y as i32 + dy) as usize;
            let rb = &b[yb * w..yb * w + w];
            let mut s = 0u64;
            let mut n = 0u64;
            let mut x = x0;
            while x < x1 {
                let va: u32 = ra[x].into();
                let vb: u32 = rb[(x as i32 + dx) as usize].into();
                s += va.abs_diff(vb) as u64;
                n += 1;
                x += step;
            }
            (s, n)
        })
        .reduce(|| (0, 0), |p, q| (p.0 + q.0, p.1 + q.1));
    if count == 0 { f64::MAX } else { sum as f64 / count as f64 }
}

/// Costos de todos los desplazamientos alrededor de `center` (con una ligera preferencia por no moverse,
/// para no "inventar" desplazamientos en zonas planas o con patrones repetidos).
#[allow(clippy::too_many_arguments)]
fn shift_costs<T: Copy + Into<u32> + Sync>(
    a: &[T],
    b: &[T],
    w: usize,
    h: usize,
    center: (i32, i32),
    radius: i32,
    border: usize,
    step: usize,
    penalty: f64,
) -> Vec<((i32, i32), f64)> {
    let mut out = Vec::with_capacity(((2 * radius + 1) * (2 * radius + 1)) as usize);
    for dy in center.1 - radius..=center.1 + radius {
        for dx in center.0 - radius..=center.0 + radius {
            let c = sad(a, b, w, h, dx, dy, border, step);
            let dist = ((dx as f64).powi(2) + (dy as f64).powi(2)).sqrt();
            out.push(((dx, dy), c * (1.0 + penalty * dist)));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn best_shift<T: Copy + Into<u32> + Sync>(
    a: &[T],
    b: &[T],
    w: usize,
    h: usize,
    center: (i32, i32),
    radius: i32,
    border: usize,
    step: usize,
) -> ((i32, i32), f64) {
    shift_costs(a, b, w, h, center, radius, border, step, 0.0)
        .into_iter()
        .min_by(|p, q| p.1.total_cmp(&q.1))
        .unwrap_or(((0, 0), f64::MAX))
}

/// Qué tan nítida es una foto: energía del gradiente (filas salteadas para ir rápido).
fn sharpness(y: &[u8], w: usize, h: usize) -> f32 {
    let rows: Vec<usize> = (1..h - 1).step_by(4).collect();
    let total: u64 = rows
        .par_iter()
        .map(|&r| {
            let row = &y[r * w..r * w + w];
            let below = &y[(r + 1) * w..(r + 1) * w + w];
            let mut s = 0u64;
            for x in 0..w - 1 {
                let gx = row[x + 1].abs_diff(row[x]) as u64;
                let gy = below[x].abs_diff(row[x]) as u64;
                s += gx * gx + gy * gy;
            }
            s
        })
        .sum();
    total as f32 / (rows.len().max(1) * w) as f32
}

/// Ruido estimado (desviación estándar en niveles de 8 bits) con la mediana del laplaciano.
fn estimate_noise(y: &[u8], w: usize, h: usize) -> f32 {
    let mut samples: Vec<u16> = Vec::with_capacity((w / 3) * (h / 3));
    let mut yy = 1;
    while yy < h - 1 {
        let mut x = 1;
        while x < w - 1 {
            let c = y[yy * w + x] as i32 * 4;
            let n = y[(yy - 1) * w + x] as i32
                + y[(yy + 1) * w + x] as i32
                + y[yy * w + x - 1] as i32
                + y[yy * w + x + 1] as i32;
            samples.push((c - n).unsigned_abs() as u16);
            x += 3;
        }
        yy += 3;
    }
    if samples.is_empty() {
        return 2.0;
    }
    let mid = samples.len() / 2;
    let (_, m, _) = samples.select_nth_unstable(mid);
    // Para ruido blanco: mediana(|L|) ≈ 0.6745 * sqrt(20) * sigma.
    (*m as f32 / 3.016).clamp(0.8, 25.0)
}

/// Busca cuánto se movió cada toma respecto a la referencia (por niveles: 1/16, 1/4 y completo).
pub struct Aligner {
    w: usize,
    h: usize,
    ref_y: Vec<u8>,
    l1: Level,
    l2: Level,
}

impl Aligner {
    pub fn new(ref_y: Vec<u8>, w: usize, h: usize) -> Aligner {
        let l1 = downscale4_u8(&ref_y, w, h);
        let l2 = downscale4_u16(&l1);
        Aligner { w, h, ref_y, l1, l2 }
    }

    /// Desplazamiento (dx, dy) tal que `f(x + dx, y + dy)` corresponde a `ref(x, y)`.
    pub fn align(&self, f: &Yuv) -> (i32, i32) {
        if f.w != self.w || f.h != self.h {
            return (0, 0);
        }
        let l1 = downscale4_u8(&f.y, f.w, f.h);
        let l2 = downscale4_u16(&l1);
        // Nivel 1/16: hasta ±8 (±128 px reales). Se guardan los 4 mejores mínimos locales, porque
        // con patrones repetidos (rejas, ventanas, azulejos) el mejor a esta escala puede ser falso.
        let r2 = 8.min((self.l2.w.min(self.l2.h) / 4) as i32).max(1);
        let costs = shift_costs(&self.l2.data, &l2.data, l2.w, l2.h, (0, 0), r2, 1, 1, 0.01);
        let side = (2 * r2 + 1) as usize;
        let at = |dx: i32, dy: i32| -> f64 {
            if dx.abs() > r2 || dy.abs() > r2 {
                return f64::MAX;
            }
            costs[((dy + r2) as usize) * side + (dx + r2) as usize].1
        };
        let mut minima: Vec<((i32, i32), f64)> = costs
            .iter()
            .copied()
            .filter(|&((dx, dy), c)| {
                (-1..=1).all(|ky| (-1..=1).all(|kx| (kx == 0 && ky == 0) || at(dx + kx, dy + ky) >= c))
            })
            .collect();
        minima.sort_by(|p, q| p.1.total_cmp(&q.1));
        minima.truncate(4);
        if minima.is_empty() {
            minima.push(((0, 0), 0.0));
        }
        // Nivel 1/4: afinar ±2 alrededor de cada candidato y quedarse con el mejor.
        let mut best1 = ((0, 0), f64::MAX);
        for (c, _) in minima {
            let r = best_shift(&self.l1.data, &l1.data, l1.w, l1.h, (c.0 * 4, c.1 * 4), 2, 4, 2);
            let dist = ((r.0.0 as f64).powi(2) + (r.0.1 as f64).powi(2)).sqrt();
            let cost = r.1 * (1.0 + 0.002 * dist);
            if cost < best1.1 {
                best1 = (r.0, cost);
            }
        }
        let s1 = best1.0;
        // Tamaño completo: afinar ±2 con muestreo cada 4 píxeles.
        best_shift(&self.ref_y, &f.y, f.w, f.h, (s1.0 * 4, s1.1 * 4), 2, 16, 4).0
    }
}

struct Accum {
    w: usize,
    h: usize,
    al: Aligner,
    acc_y: Vec<u32>,
    wt_y: Vec<u16>,
    acc_u: Vec<u32>,
    acc_v: Vec<u32>,
    wt_c: Vec<u16>,
    lut: [u16; 256],
    noise: f32,
}

impl Accum {
    fn new(reference: Yuv) -> Accum {
        let (w, h) = (reference.w, reference.h);
        let noise = estimate_noise(&reference.y, w, h);
        let t0 = 3.5 * noise + 3.0;
        let t1 = 3.0 * t0;
        let mut lut = [0u16; 256];
        for (d, l) in lut.iter_mut().enumerate() {
            let d = d as f32;
            *l = if d <= t0 {
                256
            } else if d >= t1 {
                0
            } else {
                (256.0 * (t1 - d) / (t1 - t0)).round() as u16
            };
        }
        let acc_y: Vec<u32> = reference.y.par_iter().map(|&v| v as u32 * 256).collect();
        let wt_y = vec![256u16; w * h];
        let acc_u: Vec<u32> = reference.u.par_iter().map(|&v| v as u32 * 256).collect();
        let acc_v: Vec<u32> = reference.v.par_iter().map(|&v| v as u32 * 256).collect();
        let wt_c = vec![256u16; (w / 2) * (h / 2)];
        let al = Aligner::new(reference.y, w, h);
        Accum { w, h, al, acc_y, wt_y, acc_u, acc_v, wt_c, lut, noise }
    }

    fn add(&mut self, f: &Yuv) -> FrameStat {
        let (w, h) = (self.w, self.h);
        let (dx, dy) = self.al.align(f);
        let lut = self.lut;
        let ref_y = &self.al.ref_y;
        let src = &f.y;
        let x0 = (-dx).max(0) as usize;
        let x1 = (w as i32 - dx).min(w as i32).max(0) as usize;
        let used: u64 = self
            .acc_y
            .par_chunks_mut(w)
            .zip(self.wt_y.par_chunks_mut(w))
            .enumerate()
            .map(|(y, (acc, wt))| {
                let sy = y as i32 + dy;
                if sy < 0 || sy >= h as i32 || x1 <= x0 {
                    return 0u64;
                }
                let srow = &src[sy as usize * w..sy as usize * w + w];
                let rrow = &ref_y[y * w..y * w + w];
                let mut n = 0u64;
                for x in x0..x1 {
                    let v = srow[(x as i32 + dx) as usize];
                    let k = lut[v.abs_diff(rrow[x]) as usize];
                    acc[x] += k as u32 * v as u32;
                    wt[x] += k;
                    n += (k > 128) as u64;
                }
                n
            })
            .sum();

        // Color a media resolución, con el peso del píxel de luz correspondiente.
        let (cw, ch) = (w / 2, h / 2);
        let cdx = (dx as f32 / 2.0).round() as i32;
        let cdy = (dy as f32 / 2.0).round() as i32;
        let (su, sv) = (&f.u, &f.v);
        self.acc_u
            .par_chunks_mut(cw)
            .zip(self.acc_v.par_chunks_mut(cw))
            .zip(self.wt_c.par_chunks_mut(cw))
            .enumerate()
            .for_each(|(cy, ((au, av), wc))| {
                let scy = cy as i32 + cdy;
                let ly = cy * 2;
                let sly = ly as i32 + dy;
                if scy < 0 || scy >= ch as i32 || sly < 0 || sly >= h as i32 {
                    return;
                }
                let urow = &su[scy as usize * cw..scy as usize * cw + cw];
                let vrow = &sv[scy as usize * cw..scy as usize * cw + cw];
                let rrow = &ref_y[ly * w..ly * w + w];
                let lrow = &src[sly as usize * w..sly as usize * w + w];
                for cx in 0..cw {
                    let scx = cx as i32 + cdx;
                    let lx = cx as i32 * 2;
                    let slx = lx + dx;
                    if scx < 0 || scx >= cw as i32 || slx < 0 || slx >= w as i32 {
                        continue;
                    }
                    let d = lrow[slx as usize].abs_diff(rrow[lx as usize]);
                    let k = lut[d as usize];
                    au[cx] += k as u32 * urow[scx as usize] as u32;
                    av[cx] += k as u32 * vrow[scx as usize] as u32;
                    wc[cx] += k;
                }
            });

        FrameStat { dx, dy, sharpness: 0.0, used_fraction: used as f32 / (w * h) as f32 }
    }

    fn finish(self, recipe: Recipe) -> Rgba {
        // Promedios en escala x16 (0..4080) para no perder los decimales del promedio.
        let avg = |acc: &[u32], wt: &[u16]| -> Vec<u16> {
            acc.par_iter()
                .zip(wt.par_iter())
                .map(|(&a, &k)| ((a as u64 * 16 + k as u64 / 2) / k.max(1) as u64).min(4080) as u16)
                .collect()
        };
        let yv = avg(&self.acc_y, &self.wt_y);
        let uv = avg(&self.acc_u, &self.wt_c);
        let vv = avg(&self.acc_v, &self.wt_c);
        drop(self.acc_y);
        drop(self.wt_y);
        render(yv, uv, vv, self.w, self.h, recipe, self.noise)
    }
}

/// Peso (0..1) de un tono verde/amarillo, como el de las hojas, a partir del color (U, V).
fn foliage_weight(u: f32, v: f32) -> f32 {
    let chroma = (u * u + v * v).sqrt();
    if chroma < 1.0 {
        return 0.0;
    }
    let mut ang = v.atan2(u).to_degrees();
    if ang < 0.0 {
        ang += 360.0;
    }
    let d = (ang - 212.0).abs();
    let hue = (1.0 - d / 55.0).clamp(0.0, 1.0);
    // Poco efecto en grises (casi sin color) para no teñirlos.
    hue * (chroma / (18.0 * 16.0)).clamp(0.0, 1.0)
}

/// Revelado final común: ruido de color, nitidez, claridad, curva, saturación y, bajo el agua,
/// corrección de color por canal. Entradas en escala x16 (0..4080), U/V centrados en 2048.
#[allow(clippy::needless_range_loop)]
fn render(
    mut yv: Vec<u16>,
    mut uv: Vec<u16>,
    mut vv: Vec<u16>,
    w: usize,
    h: usize,
    recipe: Recipe,
    noise: f32,
) -> Rgba {
    let (cw, ch) = (w / 2, h / 2);
    let rc = recipe.chroma_denoise();
    if rc > 0 {
        uv = box_blur(&uv, cw, ch, rc);
        vv = box_blur(&vv, cw, ch, rc);
    }
    let (rs, amount) = recipe.sharpen();
    // Menos enfoque si hay mucho ruido (no queremos realzar granos).
    let amount = amount * (1.0 - (noise / 20.0)).clamp(0.4, 1.0);
    if amount > 0.0 {
        let blurred = box_blur(&yv, w, h, rs);
        yv.par_iter_mut().zip(blurred.par_iter()).for_each(|(p, &b)| {
            let v = *p as f32 + amount * (*p as f32 - b as f32);
            *p = v.clamp(0.0, 4080.0) as u16;
        });
    }
    if let Some((r, k)) = recipe.clarity() {
        let wide = box_blur(&box_blur(&yv, w, h, r), w, h, r);
        yv.par_iter_mut().zip(wide.par_iter()).for_each(|(p, &b)| {
            let v = *p as f32 + k * (*p as f32 - b as f32);
            *p = v.clamp(0.0, 4080.0) as u16;
        });
    }

    // Tabla de ganancia por nivel de luz: la curva se aplica a la luz y el color se conserva.
    let gain: Vec<f32> = (0..=4080)
        .map(|i| {
            let x = i as f32 / 4080.0;
            let t = recipe.curve(x);
            if x < 1e-4 { recipe.curve(1e-4) / 1e-4 } else { t / x }
        })
        .collect();
    let sat = recipe.saturation();
    let plants = recipe == Recipe::Plants;
    let pixel = |x: usize, y: usize| -> [f32; 3] {
        let cy = (y / 2).min(ch - 1);
        let cx = (x / 2).min(cw - 1);
        let yy = yv[y * w + x] as f32;
        let u = uv[cy * cw + cx] as f32 - 2048.0;
        let v = vv[cy * cw + cx] as f32 - 2048.0;
        let g = gain[yv[y * w + x] as usize];
        let yt = yy * g;
        let s = if plants { sat * (1.0 + 0.15 * foliage_weight(u, v)) } else { sat };
        let r = yy + 1.402 * v;
        let gg = yy - 0.344_136 * u - 0.714_136 * v;
        let b = yy + 1.772 * u;
        [yt + (r * g - yt) * s, yt + (gg * g - yt) * s, yt + (b * g - yt) * s]
    };

    // Bajo el agua: 1) balance "mundo gris" (el rojo se pierde con la profundidad), con límites;
    // 2) estirar niveles en común para quitar la neblina.
    let mut fix: Option<([f32; 3], [f32; 3], f32)> = None;
    if recipe == Recipe::Underwater {
        let mut sum = [0.0f64; 3];
        let mut n = 0.0f64;
        let mut samples: Vec<[f32; 3]> = Vec::new();
        let mut y = 0;
        while y < h {
            let mut x = 0;
            while x < w {
                let p = pixel(x, y);
                let l = 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
                if l > 4080.0 * 0.04 && l < 4080.0 * 0.96 {
                    for c in 0..3 {
                        sum[c] += p[c].max(1.0) as f64;
                    }
                    n += 1.0;
                }
                samples.push(p);
                x += 7;
            }
            y += 7;
        }
        if n > 10.0 && !samples.is_empty() {
            let m = [sum[0] / n, sum[1] / n, sum[2] / n];
            let gains = [(m[1] / m[0]).clamp(1.0, 4.0) as f32, 1.0, (m[1] / m[2]).clamp(0.6, 2.0) as f32];
            let mut lo = [0.0f32; 3];
            let mut maxes: Vec<f32> = Vec::with_capacity(samples.len());
            for c in 0..3 {
                let mut v: Vec<f32> = samples.iter().map(|p| p[c] * gains[c]).collect();
                v.sort_by(|a, b| a.total_cmp(b));
                lo[c] = v[(v.len() as f32 * 0.005) as usize];
            }
            for p in &samples {
                maxes.push((0..3).map(|c| p[c] * gains[c] - lo[c]).fold(0.0, f32::max));
            }
            maxes.sort_by(|a, b| a.total_cmp(b));
            let hi = maxes[((maxes.len() as f32 * 0.995) as usize).min(maxes.len() - 1)].max(400.0);
            let stretch = (4080.0 / hi).clamp(1.0, 1.6);
            fix = Some((gains, lo, stretch));
        }
    }

    let mut data = vec![0u8; w * h * 4];
    data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let mut p = pixel(x, y);
            if let Some((gains, lo, stretch)) = &fix {
                for c in 0..3 {
                    let corrected = (p[c] * gains[c] - lo[c]) * stretch;
                    // Mezcla con el original para que no se vea artificial.
                    p[c] = corrected * 0.9 + p[c] * 0.1;
                }
            }
            let o = x * 4;
            row[o] = (p[0] / 16.0).round().clamp(0.0, 255.0) as u8;
            row[o + 1] = (p[1] / 16.0).round().clamp(0.0, 255.0) as u8;
            row[o + 2] = (p[2] / 16.0).round().clamp(0.0, 255.0) as u8;
            row[o + 3] = 255;
        }
    });
    Rgba { w, h, data }
}

/// Apilado de enfoque: varias tomas con el enfoque en distintas distancias se juntan tomando de
/// cada zona la toma más nítida (útil en macro, flores e insectos quietos).
pub struct FocusStacker {
    recipe: Recipe,
    w: usize,
    h: usize,
    al: Option<Aligner>,
    acc_y: Vec<f32>,
    acc_u: Vec<f32>,
    acc_v: Vec<f32>,
    wsum: Vec<f32>,
    noise: f32,
    pub stats: Vec<FrameStat>,
}

impl FocusStacker {
    pub fn new(recipe: Recipe) -> FocusStacker {
        FocusStacker {
            recipe,
            w: 0,
            h: 0,
            al: None,
            acc_y: Vec::new(),
            acc_u: Vec::new(),
            acc_v: Vec::new(),
            wsum: Vec::new(),
            noise: 2.0,
            stats: Vec::new(),
        }
    }

    pub fn frames(&self) -> usize {
        self.stats.len()
    }

    /// Nitidez local a media resolución (laplaciano suavizado).
    fn energy(f: &Yuv) -> Vec<f32> {
        let (cw, ch) = (f.w / 2, f.h / 2);
        let mut half = vec![0u16; cw * ch];
        half.par_chunks_mut(cw).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let a = (2 * y) * f.w + 2 * x;
                *o = f.y[a] as u16 + f.y[a + 1] as u16 + f.y[a + f.w] as u16 + f.y[a + f.w + 1] as u16;
            }
        });
        let mut lap = vec![0u16; cw * ch];
        lap.par_chunks_mut(cw).enumerate().for_each(|(y, row)| {
            if y == 0 || y + 1 >= ch {
                return;
            }
            for x in 1..cw - 1 {
                let c = half[y * cw + x] as i32 * 4;
                let n = half[(y - 1) * cw + x] as i32
                    + half[(y + 1) * cw + x] as i32
                    + half[y * cw + x - 1] as i32
                    + half[y * cw + x + 1] as i32;
                row[x] = ((c - n).unsigned_abs() / 4).min(4080) as u16;
            }
        });
        let smooth = box_blur(&box_blur(&lap, cw, ch, 3), cw, ch, 3);
        smooth.into_iter().map(|v| v as f32).collect()
    }

    pub fn push(&mut self, f: Yuv) {
        if self.al.is_none() {
            self.w = f.w;
            self.h = f.h;
            self.noise = estimate_noise(&f.y, f.w, f.h);
            self.acc_y = vec![0.0; f.w * f.h];
            self.acc_u = vec![0.0; (f.w / 2) * (f.h / 2)];
            self.acc_v = vec![0.0; (f.w / 2) * (f.h / 2)];
            self.wsum = vec![0.0; (f.w / 2) * (f.h / 2)];
            self.al = Some(Aligner::new(f.y.clone(), f.w, f.h));
        }
        if f.w != self.w || f.h != self.h {
            return;
        }
        let (dx, dy) = self.al.as_ref().map(|a| a.align(&f)).unwrap_or((0, 0));
        let (w, h) = (self.w, self.h);
        let (cw, ch) = (w / 2, h / 2);
        let e = Self::energy(&f);
        // Peso fuerte para la toma más nítida en cada zona.
        let cdx = (dx as f32 / 2.0).round() as i32;
        let cdy = (dy as f32 / 2.0).round() as i32;
        let weight = |cx: usize, cy: usize| -> Option<f32> {
            let sx = cx as i32 + cdx;
            let sy = cy as i32 + cdy;
            if sx < 0 || sy < 0 || sx >= cw as i32 || sy >= ch as i32 {
                return None;
            }
            let v = e[sy as usize * cw + sx as usize] / 4.0 + 0.5;
            Some((v * v) * (v * v) * 1e-2)
        };
        // Color y suma de pesos a media resolución.
        self.acc_u
            .par_chunks_mut(cw)
            .zip(self.acc_v.par_chunks_mut(cw))
            .zip(self.wsum.par_chunks_mut(cw))
            .enumerate()
            .for_each(|(cy, ((au, av), ws))| {
                for cx in 0..cw {
                    if let Some(k) = weight(cx, cy) {
                        let s = (cy as i32 + cdy) as usize * cw + (cx as i32 + cdx) as usize;
                        au[cx] += k * f.u[s] as f32;
                        av[cx] += k * f.v[s] as f32;
                        ws[cx] += k;
                    }
                }
            });
        // Luz a resolución completa con el peso del bloque 2x2.
        self.acc_y.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let sy = y as i32 + dy;
            if sy < 0 || sy >= h as i32 {
                return;
            }
            for (x, out) in row.iter_mut().enumerate() {
                let sx = x as i32 + dx;
                if sx < 0 || sx >= w as i32 {
                    continue;
                }
                if let Some(k) = weight(x / 2, y / 2) {
                    *out += k * f.y[sy as usize * w + sx as usize] as f32;
                }
            }
        });
        self.stats.push(FrameStat { dx, dy, sharpness: 0.0, used_fraction: 1.0 });
    }

    pub fn finish(self) -> Option<Rgba> {
        self.al.as_ref()?;
        let (w, h) = (self.w, self.h);
        let cw = w / 2;
        let ch = h / 2;
        let ws = &self.wsum;
        let yv: Vec<u16> = self
            .acc_y
            .par_iter()
            .enumerate()
            .map(|(i, a)| {
                let (x, y) = (i % w, i / w);
                let k = ws[(y / 2).min(ch - 1) * cw + (x / 2).min(cw - 1)];
                if k > 0.0 { ((a / k) * 16.0).clamp(0.0, 4080.0) as u16 } else { 0 }
            })
            .collect();
        let cvt = |acc: &[f32]| -> Vec<u16> {
            acc.par_iter()
                .zip(ws.par_iter())
                .map(|(a, k)| if *k > 0.0 { ((a / k) * 16.0).clamp(0.0, 4080.0) as u16 } else { 2048 })
                .collect()
        };
        let uv = cvt(&self.acc_u);
        let vv = cvt(&self.acc_v);
        Some(render(yv, uv, vv, w, h, self.recipe, self.noise))
    }
}

/// Desenfoque de caja separable (radio `r`), con los bordes repetidos.
#[allow(clippy::needless_range_loop)]
fn box_blur(src: &[u16], w: usize, h: usize, r: usize) -> Vec<u16> {
    let n = (2 * r + 1) as u32;
    let mut tmp = vec![0u16; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = &src[y * w..y * w + w];
        for x in 0..w {
            let mut acc = 0u32;
            for k in 0..=2 * r {
                let xi = (x + k).saturating_sub(r).min(w - 1);
                acc += s[xi] as u32;
            }
            row[x] = (acc / n) as u16;
        }
    });
    let mut out = vec![0u16; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut acc = 0u32;
            for k in 0..=2 * r {
                let yi = (y + k).saturating_sub(r).min(h - 1);
                acc += tmp[yi * w + x] as u32;
            }
            *o = (acc / n) as u16;
        }
    });
    out
}

/// Junta las tomas de una ráfaga y produce la foto final.
pub struct Stacker {
    recipe: Recipe,
    candidates: usize,
    pending: Vec<(Yuv, f32)>,
    accum: Option<Accum>,
    pub stats: Vec<FrameStat>,
}

impl Stacker {
    /// `candidates`: cuántas de las primeras tomas se comparan para elegir la referencia.
    pub fn new(recipe: Recipe, candidates: usize) -> Stacker {
        Stacker { recipe, candidates: candidates.max(1), pending: Vec::new(), accum: None, stats: Vec::new() }
    }

    pub fn frames(&self) -> usize {
        self.stats.len() + self.pending.len()
    }

    pub fn push(&mut self, f: Yuv) {
        if let Some(a) = &mut self.accum {
            if f.w != a.w || f.h != a.h {
                return;
            }
            let s = sharpness(&f.y, f.w, f.h);
            let mut st = a.add(&f);
            st.sharpness = s;
            self.stats.push(st);
            return;
        }
        if let Some((first, _)) = self.pending.first()
            && (first.w != f.w || first.h != f.h)
        {
            return;
        }
        let s = sharpness(&f.y, f.w, f.h);
        self.pending.push((f, s));
        if self.pending.len() >= self.candidates {
            self.start();
        }
    }

    fn start(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let best = self
            .pending
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let (reference, rs) = self.pending.swap_remove(best);
        let mut acc = Accum::new(reference);
        self.stats.push(FrameStat { dx: 0, dy: 0, sharpness: rs, used_fraction: 1.0 });
        for (f, s) in std::mem::take(&mut self.pending) {
            let mut st = acc.add(&f);
            st.sharpness = s;
            self.stats.push(st);
        }
        self.accum = Some(acc);
    }

    /// Regresa la foto final (o `None` si no llegó ninguna toma).
    pub fn finish(mut self) -> Option<Rgba> {
        if self.accum.is_none() {
            self.start();
        }
        let recipe = self.recipe;
        self.accum.map(|a| a.finish(recipe))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generador pseudoaleatorio pequeño (no queremos dependencias solo para pruebas).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }
        fn gauss(&mut self) -> f32 {
            let mut s = 0.0;
            for _ in 0..6 {
                s += self.next();
            }
            (s - 3.0) * 1.414
        }
    }

    /// Escena con bordes, texto y degradados (valor "real" sin ruido).
    fn scene(x: f32, y: f32) -> (f32, f32, f32) {
        let mut l = 40.0 + 120.0 * (x / 900.0);
        if ((x / 37.0).floor() as i32 + (y / 29.0).floor() as i32) % 2 == 0 {
            l += 35.0;
        }
        let cx = x - 420.0;
        let cy = y - 300.0;
        if cx * cx + cy * cy < 120.0 * 120.0 {
            l = 220.0;
        }
        if (y as i32 / 6) % 9 == 0 && x > 600.0 {
            l = 15.0;
        }
        let u = 128.0 + 30.0 * (y / 600.0) - 15.0;
        let v = 128.0 + 25.0 * (x / 900.0) - 12.0;
        (l, u, v)
    }

    fn make_frame(w: usize, h: usize, dx: f32, dy: f32, noise: f32, rng: &mut Rng) -> Yuv {
        let mut y = vec![0u8; w * h];
        let mut u = vec![0u8; w * h / 4];
        let mut v = vec![0u8; w * h / 4];
        for yy in 0..h {
            for xx in 0..w {
                let (l, _, _) = scene(xx as f32 + dx, yy as f32 + dy);
                y[yy * w + xx] = (l + noise * rng.gauss()).round().clamp(0.0, 255.0) as u8;
            }
        }
        for yy in 0..h / 2 {
            for xx in 0..w / 2 {
                let (_, cu, cv) = scene(xx as f32 * 2.0 + dx, yy as f32 * 2.0 + dy);
                u[yy * (w / 2) + xx] = (cu + noise * 0.5 * rng.gauss()).round().clamp(0.0, 255.0) as u8;
                v[yy * (w / 2) + xx] = (cv + noise * 0.5 * rng.gauss()).round().clamp(0.0, 255.0) as u8;
            }
        }
        Yuv { w, h, y, u, v }
    }

    #[test]
    fn from_planes_nv21() {
        let (w, h) = (8usize, 4usize);
        let y: Vec<u8> = (0..(10 * h)).map(|i| i as u8).collect(); // paso de fila 10
        // NV21 entrelazado V,U con paso de fila 10
        let mut vu = [0u8; 10 * 2];
        for r in 0..2 {
            for c in 0..4 {
                vu[r * 10 + c * 2] = 100 + (r * 4 + c) as u8; // V
                vu[r * 10 + c * 2 + 1] = 50 + (r * 4 + c) as u8; // U
            }
        }
        let f = Yuv::from_planes(w, h, &y, 10, &vu[1..], &vu[..], 10, 2).unwrap();
        assert_eq!(f.y[8], 10);
        assert_eq!(f.u, vec![50, 51, 52, 53, 54, 55, 56, 57]);
        assert_eq!(f.v, vec![100, 101, 102, 103, 104, 105, 106, 107]);
    }

    #[test]
    fn stacking_aligns_and_denoises() {
        let (w, h) = (960usize, 640usize);
        let mut rng = Rng(0x1234_5678_9abc);
        let shifts = [(0.0, 0.0), (5.0, -3.0), (-7.0, 2.0), (12.0, 9.0), (-3.0, -11.0), (1.0, 6.0)];
        let noise = 12.0;
        let mut st = Stacker::new(Recipe::Plain, 1);
        for &(dx, dy) in &shifts {
            st.push(make_frame(w, h, dx, dy, noise, &mut rng));
        }
        // La referencia es la primera. Una toma generada con la escena corrida (+dx, +dy) se
        // empata con la referencia leyendo en (x - dx, y - dy).
        for (i, s) in st.stats.iter().enumerate() {
            assert_eq!((s.dx, s.dy), (-shifts[i].0 as i32, -shifts[i].1 as i32), "toma {i}: {s:?}");
            assert!(s.used_fraction > 0.85, "toma {i} usada {}", s.used_fraction);
        }

        // Error de la foto apilada contra la escena limpia (solo luz, lejos de bordes).
        let out = st.finish().unwrap();
        let single = make_frame(w, h, 0.0, 0.0, noise, &mut Rng(99));
        let mut err_stack = 0.0f64;
        let mut err_single = 0.0f64;
        let mut n = 0.0f64;
        for yy in (20..h - 20).step_by(3) {
            for xx in (20..w - 20).step_by(3) {
                let (l, _, _) = scene(xx as f32, yy as f32);
                let o = (yy * w + xx) * 4;
                // luz aproximada desde RGB
                let r = out.data[o] as f64;
                let g = out.data[o + 1] as f64;
                let b = out.data[o + 2] as f64;
                let ly = 0.299 * r + 0.587 * g + 0.114 * b;
                err_stack += (ly - l as f64).powi(2);
                err_single += (single.y[yy * w + xx] as f64 - l as f64).powi(2);
                n += 1.0;
            }
        }
        let rmse_stack = (err_stack / n).sqrt();
        let rmse_single = (err_single / n).sqrt();
        eprintln!("RMSE una toma {rmse_single:.2}, apilada {rmse_stack:.2}");
        assert!(rmse_stack < rmse_single * 0.65, "{rmse_stack} vs {rmse_single}");
    }

    #[test]
    fn moving_object_is_rejected() {
        let (w, h) = (640usize, 480usize);
        let mut rng = Rng(42);
        let mut st = Stacker::new(Recipe::Plain, 1);
        let reference = make_frame(w, h, 0.0, 0.0, 4.0, &mut rng);
        let keep = reference.y.clone();
        st.push(reference);
        for _ in 0..4 {
            let mut f = make_frame(w, h, 0.0, 0.0, 4.0, &mut rng);
            // Un "carro" blanco que no estaba en la referencia.
            for yy in 300..360 {
                for xx in 100..220 {
                    f.y[yy * w + xx] = 250;
                }
            }
            st.push(f);
        }
        let out = st.finish().unwrap();
        // Donde estaba el objeto debe parecerse a la referencia, no al objeto.
        let mut diff = 0.0;
        let mut n = 0.0;
        for yy in 310..350 {
            for xx in 110..210 {
                let o = (yy * w + xx) * 4;
                let ly = 0.299 * out.data[o] as f32
                    + 0.587 * out.data[o + 1] as f32
                    + 0.114 * out.data[o + 2] as f32;
                diff += (ly - keep[yy * w + xx] as f32).abs();
                n += 1.0;
            }
        }
        assert!(diff / n < 25.0, "fantasma: diferencia media {}", diff / n);
    }

    #[test]
    fn picks_sharpest_reference() {
        let (w, h) = (640usize, 480usize);
        let mut rng = Rng(7);
        let mut blurred = make_frame(w, h, 0.0, 0.0, 2.0, &mut rng);
        // Desenfoque horizontal fuerte en la primera (dedo en el botón).
        let src = blurred.y.clone();
        for yy in 0..h {
            for xx in 6..w - 6 {
                let mut s = 0u32;
                for k in 0..13 {
                    s += src[yy * w + xx + k - 6] as u32;
                }
                blurred.y[yy * w + xx] = (s / 13) as u8;
            }
        }
        let mut st = Stacker::new(Recipe::Night, 3);
        st.push(blurred);
        st.push(make_frame(w, h, 3.0, 0.0, 2.0, &mut rng));
        st.push(make_frame(w, h, 0.0, 2.0, 2.0, &mut rng));
        assert_eq!(st.frames(), 3);
        // La referencia elegida (primer dato) no debe ser la movida.
        assert!(st.stats[0].sharpness > st.stats.iter().map(|s| s.sharpness).fold(f32::MAX, f32::min));
        assert!(st.finish().is_some());
    }

    #[test]
    fn colors_convert_correctly() {
        // Imagen plana: rojo puro en YUV de rango completo (BT.601).
        let (w, h) = (64usize, 48usize);
        let f = Yuv { w, h, y: vec![76; w * h], u: vec![85; w * h / 4], v: vec![255; w * h / 4] };
        let out = Stacker::new(Recipe::Plain, 1);
        let mut out = out;
        out.push(f);
        let img = out.finish().unwrap();
        let c = &img.data[(24 * w + 32) * 4..(24 * w + 32) * 4 + 4];
        assert!(c[0] >= 250 && c[1] <= 5 && c[2] <= 5, "rojo salió {c:?}");
        let g = Yuv { w, h, y: vec![128; w * h], u: vec![128; w * h / 4], v: vec![128; w * h / 4] };
        let mut st = Stacker::new(Recipe::Plain, 1);
        st.push(g);
        let img = st.finish().unwrap();
        assert_eq!(&img.data[0..4], &[128, 128, 128, 255]);
    }

    /// Desenfoque horizontal de una caja de 2r+1 (para simular desenfoque de la lente).
    fn blur_frame(f: &Yuv, r: usize) -> Yuv {
        let (w, h) = (f.w, f.h);
        let mut y = f.y.clone();
        for yy in 0..h {
            for xx in 0..w {
                let mut s = 0u32;
                let mut n = 0u32;
                for k in xx.saturating_sub(r)..=(xx + r).min(w - 1) {
                    for j in yy.saturating_sub(r)..=(yy + r).min(h - 1) {
                        s += f.y[j * w + k] as u32;
                        n += 1;
                    }
                }
                y[yy * w + xx] = (s / n) as u8;
            }
        }
        Yuv { w, h, y, u: f.u.clone(), v: f.v.clone() }
    }

    fn grad_energy(img: &Rgba, x0: usize, x1: usize) -> f64 {
        let w = img.w;
        let mut e = 0.0;
        for y in 20..img.h - 20 {
            for x in x0..x1 - 1 {
                let a = img.data[(y * w + x) * 4 + 1] as f64;
                let b = img.data[(y * w + x + 1) * 4 + 1] as f64;
                e += (a - b).abs();
            }
        }
        e
    }

    #[test]
    fn focus_stack_takes_sharp_parts() {
        let (w, h) = (320usize, 240usize);
        let mut rng = Rng(5);
        let sharp = make_frame(w, h, 0.0, 0.0, 1.0, &mut rng);
        let blurred = blur_frame(&sharp, 3);
        // Toma A: izquierda nítida, derecha borrosa. Toma B: al revés.
        let mix = |left_sharp: bool| {
            let mut f = Yuv { w, h, y: sharp.y.clone(), u: sharp.u.clone(), v: sharp.v.clone() };
            for yy in 0..h {
                for xx in 0..w {
                    let use_sharp = (xx < w / 2) == left_sharp;
                    if !use_sharp {
                        f.y[yy * w + xx] = blurred.y[yy * w + xx];
                    }
                }
            }
            f
        };
        let a = mix(true);
        let b = mix(false);
        let mut st = FocusStacker::new(Recipe::Plain);
        st.push(Yuv { w, h, y: a.y.clone(), u: a.u.clone(), v: a.v.clone() });
        st.push(b);
        let out = st.finish().unwrap();
        let mut only_a = FocusStacker::new(Recipe::Plain);
        only_a.push(a);
        let ref_a = only_a.finish().unwrap();
        let left = grad_energy(&out, 20, w / 2 - 20);
        let right = grad_energy(&out, w / 2 + 20, w - 20);
        let right_a = grad_energy(&ref_a, w / 2 + 20, w - 20);
        let left_a = grad_energy(&ref_a, 20, w / 2 - 20);
        eprintln!("izq {left:.0} vs A {left_a:.0}; der {right:.0} vs A {right_a:.0}");
        assert!(right > right_a * 1.5, "la derecha debe salir nítida");
        assert!(left > left_a * 0.8, "la izquierda debe seguir nítida");
    }

    #[test]
    fn underwater_restores_red() {
        let (w, h) = (200usize, 150usize);
        // Escena gris/colorida vista "bajo el agua": rojo atenuado y tinte azul-verde.
        let mut st = Stacker::new(Recipe::Underwater, 1);
        let mut y = vec![0u8; w * h];
        let mut u = vec![0u8; w * h / 4];
        let mut v = vec![0u8; w * h / 4];
        for yy in 0..h {
            for xx in 0..w {
                let base = 60.0 + 120.0 * (xx as f32 / w as f32);
                let (r, g, b) = (base * 0.35, base * 0.9, base * 1.0);
                y[yy * w + xx] = (0.299 * r + 0.587 * g + 0.114 * b) as u8;
                if yy % 2 == 0 && xx % 2 == 0 {
                    let cb = 128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b;
                    let cr = 128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b;
                    u[(yy / 2) * (w / 2) + xx / 2] = cb as u8;
                    v[(yy / 2) * (w / 2) + xx / 2] = cr as u8;
                }
            }
        }
        st.push(Yuv { w, h, y, u, v });
        let out = st.finish().unwrap();
        let (mut sr, mut sg) = (0.0f64, 0.0f64);
        for p in out.data.chunks_exact(4) {
            sr += p[0] as f64;
            sg += p[1] as f64;
        }
        let ratio = sr / sg;
        eprintln!("rojo/verde después: {ratio:.2} (antes ~0.39)");
        assert!(ratio > 0.7, "el rojo no se recuperó: {ratio}");
    }

    #[test]
    fn foliage_weight_prefers_greens() {
        // Verde puro y amarillo-verdoso pesan; rojo y azul no.
        let uv = |r: f32, g: f32, b: f32| {
            (
                (-0.168_736 * r - 0.331_264 * g + 0.5 * b) * 16.0,
                (0.5 * r - 0.418_688 * g - 0.081_312 * b) * 16.0,
            )
        };
        let (u, v) = uv(60.0, 200.0, 40.0);
        assert!(foliage_weight(u, v) > 0.5);
        let (u, v) = uv(220.0, 30.0, 30.0);
        assert!(foliage_weight(u, v) < 0.05);
        let (u, v) = uv(30.0, 60.0, 220.0);
        assert!(foliage_weight(u, v) < 0.05);
    }

    #[test]
    fn curves_are_monotonic() {
        for r in [
            Recipe::Night,
            Recipe::Sunset,
            Recipe::Moon,
            Recipe::Plain,
            Recipe::Hdr,
            Recipe::Macro,
            Recipe::Plants,
            Recipe::Underwater,
        ] {
            let mut prev = -1.0;
            for i in 0..=1000 {
                let v = r.curve(i as f32 / 1000.0);
                assert!(v >= prev - 1e-6, "{r:?} no es creciente en {i}");
                assert!((0.0..=1.0001).contains(&v));
                prev = v;
            }
            assert!((r.curve(1.0) - 1.0).abs() < 1e-3);
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// Tiempo con el tamaño real del sensor (4080x3072, 8 tomas). Se corre a mano:
    /// `cargo test --release bench_full -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_full() {
        let (w, h) = (4080usize, 3072usize);
        let mk = |seed: u8| Yuv {
            w,
            h,
            y: (0..w * h).map(|i| ((i % w) as u32 * 255 / w as u32) as u8 ^ seed).collect(),
            u: vec![128; w * h / 4],
            v: vec![128; w * h / 4],
        };
        let t = std::time::Instant::now();
        let mut st = Stacker::new(Recipe::Night, 3);
        for i in 0..8 {
            st.push(mk(i));
        }
        let out = st.finish().unwrap();
        eprintln!("8 tomas 12.5 MP: {:?} ({} hilos)", t.elapsed(), rayon::current_num_threads());
        assert_eq!(out.data.len(), w * h * 4);
    }
}
