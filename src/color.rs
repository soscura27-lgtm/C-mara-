//! Color "de cámara profesional" sin depender de Android (para poder probarlo):
//! - Balance de blancos por temperatura (Kelvin) con las matrices de calibración del sensor,
//!   igual que lo hace un revelador DNG.
//! - Curvas de tono para los perfiles Normal, Vivo y Plano (tipo log, para editar después).

pub type M3 = [f32; 9];

pub fn mul(a: &M3, b: &M3) -> M3 {
    let mut r = [0.0; 9];
    for i in 0..3 {
        for j in 0..3 {
            r[i * 3 + j] = (0..3).map(|k| a[i * 3 + k] * b[k * 3 + j]).sum();
        }
    }
    r
}

pub fn mul_v(a: &M3, v: [f32; 3]) -> [f32; 3] {
    [
        a[0] * v[0] + a[1] * v[1] + a[2] * v[2],
        a[3] * v[0] + a[4] * v[1] + a[5] * v[2],
        a[6] * v[0] + a[7] * v[1] + a[8] * v[2],
    ]
}

fn lerp(a: &M3, b: &M3, g: f32) -> M3 {
    let mut r = [0.0; 9];
    for i in 0..9 {
        r[i] = a[i] * g + b[i] * (1.0 - g);
    }
    r
}

pub const IDENTITY: M3 = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// XYZ (blanco D50) -> sRGB lineal (blanco D65), con adaptación de Bradford.
pub const XYZ_D50_TO_SRGB: M3 = [
    3.133_856, -1.616_867, -0.490_615, //
    -0.978_768, 1.916_142, 0.033_454, //
    0.071_945, -0.228_991, 1.405_243,
];

/// Temperatura de color de los iluminantes de referencia de Camera2 (mismos códigos que EXIF).
pub fn illuminant_cct(code: u8) -> f32 {
    match code {
        17 => 2856.0, // Estándar A
        3 | 24 => 3200.0,
        15 => 3450.0,
        2 | 14 => 4150.0,
        18 => 4874.0,
        13 | 23 => 5003.0,
        1 | 4 | 9 | 20 => 5503.0,
        12 => 6430.0,
        10 | 21 => 6504.0,
        19 => 6774.0,
        11 | 22 => 7504.0,
        _ => 6504.0,
    }
}

/// Punto (x, y) del lugar de Planck para una temperatura (aproximación de Kim et al.).
pub fn planck_xy(t: f32) -> (f32, f32) {
    let t = t.clamp(1667.0, 25000.0) as f64;
    let x = if t <= 4000.0 {
        -0.266_123_9e9 / (t * t * t) - 0.234_358_9e6 / (t * t) + 0.877_695_6e3 / t + 0.179_910
    } else {
        -3.025_846_9e9 / (t * t * t) + 2.107_037_9e6 / (t * t) + 0.222_634_7e3 / t + 0.240_390
    };
    let y = if t <= 2222.0 {
        -1.106_381_4 * x.powi(3) - 1.348_110_20 * x * x + 2.185_558_32 * x - 0.202_196_83
    } else if t <= 4000.0 {
        -0.954_947_6 * x.powi(3) - 1.374_185_93 * x * x + 2.091_370_15 * x - 0.167_488_67
    } else {
        3.081_758_0 * x.powi(3) - 5.873_386_70 * x * x + 3.751_129_97 * x - 0.370_014_83
    };
    (x as f32, y as f32)
}

/// Datos de calibración del sensor (de las características de la cámara).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SensorColor {
    /// XYZ -> cámara para los dos iluminantes de referencia.
    pub color1: Option<M3>,
    pub color2: Option<M3>,
    /// Cámara (ya balanceada) -> XYZ D50.
    pub forward1: Option<M3>,
    pub forward2: Option<M3>,
    pub calib1: Option<M3>,
    pub calib2: Option<M3>,
    pub illum1: u8,
    pub illum2: u8,
}

impl SensorColor {
    pub fn usable(&self) -> bool {
        self.color1.is_some() && self.forward1.is_some()
    }

    /// Peso entre el iluminante 1 y 2 según la temperatura (interpolación en 1/T, como DNG).
    fn weight(&self, t: f32) -> f32 {
        let (mut t1, mut t2) = (illuminant_cct(self.illum1), illuminant_cct(self.illum2));
        if self.color2.is_none() || (t1 - t2).abs() < 1.0 {
            return 1.0;
        }
        let mut swap = false;
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
            swap = true;
        }
        let g = ((1.0 / t - 1.0 / t2) / (1.0 / t1 - 1.0 / t2)).clamp(0.0, 1.0);
        if swap { 1.0 - g } else { g }
    }

    /// Ganancias (R, Gpar, Gimpar, B) y matriz cámara -> sRGB para neutralizar una luz de `kelvin`.
    pub fn white_balance(&self, kelvin: f32) -> Option<([f32; 4], M3)> {
        let c1 = self.color1?;
        let f1 = self.forward1?;
        let g = self.weight(kelvin);
        let cm = match self.color2 {
            Some(c2) => lerp(&c1, &c2, g),
            None => c1,
        };
        let cc = match (self.calib1, self.calib2) {
            (Some(a), Some(b)) => lerp(&a, &b, g),
            (Some(a), None) => a,
            _ => IDENTITY,
        };
        let fm = match self.forward2 {
            Some(f2) => lerp(&f1, &f2, g),
            None => f1,
        };
        let (x, y) = planck_xy(kelvin);
        let xyz = [x / y, 1.0, (1.0 - x - y) / y];
        let n = mul_v(&mul(&cc, &cm), xyz);
        if n.iter().any(|v| *v <= 1e-4) {
            return None;
        }
        let gains = [n[1] / n[0], 1.0, 1.0, n[1] / n[2]];
        let t = mul(&XYZ_D50_TO_SRGB, &fm);
        Some((gains, t))
    }
}

/// Perfil de color (curva de tono).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Profile {
    #[default]
    Normal,
    Vivid,
    Flat,
}

impl Profile {
    pub fn label(self) -> &'static str {
        match self {
            Profile::Normal => "Normal",
            Profile::Vivid => "Vivo",
            Profile::Flat => "Plano",
        }
    }
}

fn srgb(x: f32) -> f32 {
    if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

/// Puntos (entrada lineal, salida) de la curva del perfil, `n` puntos en total.
pub fn tone_curve(profile: Profile, n: usize) -> Vec<f32> {
    let n = n.clamp(2, 128);
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        // Más puntos en las sombras, donde la curva cambia más.
        let x = (i as f32 / (n - 1) as f32).powf(2.2);
        let s = srgb(x);
        let y = match profile {
            Profile::Normal => s,
            Profile::Vivid => {
                let sm = s * s * (3.0 - 2.0 * s);
                s + (sm - s) * 0.35
            }
            Profile::Flat => {
                let k = 60.0f32;
                let lg = (1.0 + k * x).ln() / (1.0 + k).ln();
                // Un poco de compresión arriba para no quemar.
                0.85 * lg + 0.15 * s
            }
        };
        out.push(x);
        out.push(y.clamp(0.0, 1.0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // sRGB lineal (D65) <-> XYZ
    const SRGB_TO_XYZ_D65: M3 = [
        0.412_456_4,
        0.357_576_1,
        0.180_437_5, //
        0.212_672_9,
        0.715_152_2,
        0.072_175, //
        0.019_333_9,
        0.119_192,
        0.950_304_1,
    ];
    const XYZ_D65_TO_SRGB: M3 = [
        3.240_454_2,
        -1.537_138_5,
        -0.498_531_4, //
        -0.969_266,
        1.876_010_8,
        0.041_556, //
        0.055_643_4,
        -0.204_025_9,
        1.057_225_2,
    ];
    const SRGB_TO_XYZ_D50: M3 = [
        0.436_074_7,
        0.385_064_9,
        0.143_080_4, //
        0.222_504_5,
        0.716_878_6,
        0.060_616_9, //
        0.013_932_2,
        0.097_104_5,
        0.714_173_3,
    ];

    #[test]
    fn planck_points_are_sane() {
        let (x, y) = planck_xy(6504.0);
        assert!((x - 0.3135).abs() < 0.004 && (y - 0.3237).abs() < 0.006, "{x} {y}");
        let (x, y) = planck_xy(2856.0);
        assert!((x - 0.4476).abs() < 0.003 && (y - 0.4074).abs() < 0.003, "{x} {y}");
        let _ = SRGB_TO_XYZ_D65;
    }

    #[test]
    fn kelvin_on_ideal_sensor() {
        // Sensor ideal que "ve" en sRGB lineal: a 6500 K casi no hay que corregir nada.
        let s = SensorColor {
            color1: Some(XYZ_D65_TO_SRGB),
            color2: None,
            forward1: Some(SRGB_TO_XYZ_D50),
            forward2: None,
            calib1: None,
            calib2: None,
            illum1: 21,
            illum2: 0,
        };
        let (g, t) = s.white_balance(6504.0).unwrap();
        for v in [g[0], g[3]] {
            assert!((v - 1.0).abs() < 0.08, "ganancias {g:?}");
        }
        for (i, v) in t.iter().enumerate() {
            let want = if i % 4 == 0 { 1.0 } else { 0.0 };
            assert!((v - want).abs() < 0.01, "matriz {t:?}");
        }
        // Luz cálida (foco): hay que bajar el rojo y subir el azul.
        let (g3, _) = s.white_balance(3000.0).unwrap();
        assert!(g3[0] < g[0] && g3[3] > g[3], "{g3:?}");
    }

    #[test]
    fn curves_monotonic_and_bounded() {
        for p in [Profile::Normal, Profile::Vivid, Profile::Flat] {
            let c = tone_curve(p, 64);
            assert_eq!(c.len(), 128);
            assert_eq!((c[0], c[1]), (0.0, 0.0));
            assert!((c[126] - 1.0).abs() < 1e-5 && (c[127] - 1.0).abs() < 1e-3);
            for k in 1..64 {
                assert!(c[k * 2] > c[k * 2 - 2] && c[k * 2 + 1] >= c[k * 2 - 1] - 1e-6, "{p:?} en {k}");
            }
        }
        // Plano levanta las sombras respecto a Normal.
        let n = tone_curve(Profile::Normal, 64);
        let f = tone_curve(Profile::Flat, 64);
        assert!(f[21] > n[21]);
    }
}
