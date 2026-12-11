//! Escritor de DNG (RAW) en Rust puro: el mismo formato que usan Lightroom, Snapseed o
//! RawTherapee. Guarda el mosaico Bayer de 16 bits sin procesar más los datos de color del sensor.

#[derive(Clone, Debug, Default)]
pub struct DngInfo {
    pub make: String,
    pub model: String,
    pub software: String,
    /// "AAAA:MM:DD HH:MM:SS"
    pub datetime: String,
    pub orientation_deg: i32,
    /// 0 RGGB, 1 GRBG, 2 GBRG, 3 BGGR (como en Camera2).
    pub cfa: u8,
    pub black: [f32; 4],
    pub white: u32,
    /// Matrices 3x3 como fracciones (numerador, denominador).
    pub color1: Option<[(i32, i32); 9]>,
    pub color2: Option<[(i32, i32); 9]>,
    pub forward1: Option<[(i32, i32); 9]>,
    pub forward2: Option<[(i32, i32); 9]>,
    pub calib1: Option<[(i32, i32); 9]>,
    pub calib2: Option<[(i32, i32); 9]>,
    pub illum1: u8,
    pub illum2: u8,
    /// Neutro de la toma (R, G, B), en fracciones.
    pub neutral: Option<[(i32, i32); 3]>,
    pub noise_profile: Vec<f64>,
    pub exposure_ns: i64,
    pub iso: i32,
    pub f_number: f32,
    pub focal_mm: f32,
    /// Área activa (arriba, izquierda, abajo, derecha) si la imagen trae bordes.
    pub active_area: Option<[u32; 4]>,
}

const BYTE: u16 = 1;
const ASCII: u16 = 2;
const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const UNDEFINED: u16 = 7;
const SRATIONAL: u16 = 10;
const DOUBLE: u16 = 12;

struct Tag {
    id: u16,
    typ: u16,
    count: u32,
    data: Vec<u8>,
}

fn ascii(id: u16, s: &str) -> Tag {
    let mut d: Vec<u8> = s.bytes().filter(|b| b.is_ascii() && *b != 0).collect();
    d.push(0);
    Tag { id, typ: ASCII, count: d.len() as u32, data: d }
}
fn shorts(id: u16, v: &[u16]) -> Tag {
    Tag { id, typ: SHORT, count: v.len() as u32, data: v.iter().flat_map(|x| x.to_le_bytes()).collect() }
}
fn longs(id: u16, v: &[u32]) -> Tag {
    Tag { id, typ: LONG, count: v.len() as u32, data: v.iter().flat_map(|x| x.to_le_bytes()).collect() }
}
fn bytes(id: u16, v: &[u8]) -> Tag {
    Tag { id, typ: BYTE, count: v.len() as u32, data: v.to_vec() }
}
fn rationals(id: u16, v: &[(u32, u32)]) -> Tag {
    let mut d = Vec::new();
    for (n, den) in v {
        d.extend_from_slice(&n.to_le_bytes());
        d.extend_from_slice(&(*den).max(1).to_le_bytes());
    }
    Tag { id, typ: RATIONAL, count: v.len() as u32, data: d }
}
fn srationals(id: u16, v: &[(i32, i32)]) -> Tag {
    let mut d = Vec::new();
    for (n, den) in v {
        d.extend_from_slice(&n.to_le_bytes());
        d.extend_from_slice(&(if *den == 0 { 1 } else { *den }).to_le_bytes());
    }
    Tag { id, typ: SRATIONAL, count: v.len() as u32, data: d }
}
fn doubles(id: u16, v: &[f64]) -> Tag {
    Tag { id, typ: DOUBLE, count: v.len() as u32, data: v.iter().flat_map(|x| x.to_le_bytes()).collect() }
}

/// IFD con su zona de datos, empezando en `offset` dentro del archivo.
fn ifd(tags: &mut [Tag], offset: u32) -> Vec<u8> {
    tags.sort_by_key(|t| t.id);
    let data_start = offset + 2 + 12 * tags.len() as u32 + 4;
    let mut out = Vec::new();
    let mut extra = Vec::new();
    out.extend_from_slice(&(tags.len() as u16).to_le_bytes());
    for t in tags.iter() {
        out.extend_from_slice(&t.id.to_le_bytes());
        out.extend_from_slice(&t.typ.to_le_bytes());
        out.extend_from_slice(&t.count.to_le_bytes());
        if t.data.len() <= 4 {
            let mut v = t.data.clone();
            v.resize(4, 0);
            out.extend_from_slice(&v);
        } else {
            let o = data_start + extra.len() as u32;
            out.extend_from_slice(&o.to_le_bytes());
            extra.extend_from_slice(&t.data);
            while extra.len() % 4 != 0 {
                extra.push(0);
            }
        }
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&extra);
    out
}

fn fraction(v: f64, den: u32) -> (u32, u32) {
    ((v.max(0.0) * den as f64).round() as u32, den)
}

/// Arma el archivo DNG. `raw` son `w * h` muestras de 16 bits del mosaico Bayer.
pub fn write_dng(raw: &[u16], w: u32, h: u32, info: &DngInfo) -> Vec<u8> {
    let cfa: [u8; 4] = match info.cfa {
        1 => [1, 0, 2, 1],
        2 => [1, 2, 0, 1],
        3 => [2, 1, 1, 0],
        _ => [0, 1, 1, 2],
    };
    let orientation = crate::exif::orientation_tag(info.orientation_deg);

    // IFD de EXIF (posición provisional; se corrige al final).
    let mut exif = vec![
        Tag { id: 36864, typ: UNDEFINED, count: 4, data: b"0230".to_vec() },
        ascii(36867, &info.datetime),
        shorts(34855, &[info.iso.clamp(0, 65535) as u16]),
    ];
    if info.exposure_ns > 0 {
        let us = (info.exposure_ns as f64 / 1000.0).round().max(1.0) as u32;
        exif.push(rationals(33434, &[(us, 1_000_000)]));
    }
    if info.f_number > 0.0 {
        exif.push(rationals(33437, &[fraction(info.f_number as f64, 100)]));
    }
    if info.focal_mm > 0.0 {
        exif.push(rationals(37386, &[fraction(info.focal_mm as f64, 100)]));
    }

    let build_main = |exif_off: u32, strip_off: u32| -> Vec<Tag> {
        let mut t = vec![
            longs(254, &[0]),
            longs(256, &[w]),
            longs(257, &[h]),
            shorts(258, &[16]),
            shorts(259, &[1]),
            shorts(262, &[32803]),
            ascii(271, &info.make),
            ascii(272, &info.model),
            longs(273, &[strip_off]),
            shorts(274, &[orientation]),
            shorts(277, &[1]),
            longs(278, &[h]),
            longs(279, &[w * h * 2]),
            shorts(284, &[1]),
            ascii(305, &info.software),
            ascii(306, &info.datetime),
            shorts(33421, &[2, 2]),
            bytes(33422, &cfa),
            longs(34665, &[exif_off]),
            bytes(50706, &[1, 4, 0, 0]),
            bytes(50707, &[1, 1, 0, 0]),
            ascii(50708, &format!("{} {}", info.make, info.model)),
            bytes(50710, &[0, 1, 2]),
            shorts(50711, &[1]),
            shorts(50713, &[2, 2]),
            rationals(50714, &info.black.map(|b| fraction(b as f64, 100))),
            longs(50717, &[info.white.max(1)]),
            shorts(50778, &[if info.illum1 == 0 { 21 } else { info.illum1 as u16 }]),
        ];
        let mat = |id: u16, m: &Option<[(i32, i32); 9]>| m.as_ref().map(|m| srationals(id, m));
        let identity = [(1, 1), (0, 1), (0, 1), (0, 1), (1, 1), (0, 1), (0, 1), (0, 1), (1, 1)];
        t.push(srationals(50721, info.color1.as_ref().unwrap_or(&identity)));
        if let Some(m) = mat(50722, &info.color2) {
            t.push(m);
            t.push(shorts(50779, &[if info.illum2 == 0 { 17 } else { info.illum2 as u16 }]));
        }
        if let Some(m) = mat(50723, &info.calib1) {
            t.push(m);
        }
        if info.color2.is_some()
            && let Some(m) = mat(50724, &info.calib2)
        {
            t.push(m);
        }
        if let Some(m) = mat(50964, &info.forward1) {
            t.push(m);
        }
        if info.color2.is_some()
            && let Some(m) = mat(50965, &info.forward2)
        {
            t.push(m);
        }
        if let Some(n) = &info.neutral {
            let v: Vec<(u32, u32)> = n.iter().map(|(a, b)| (*a.max(&0) as u32, (*b).max(1) as u32)).collect();
            t.push(rationals(50728, &v));
        }
        if !info.noise_profile.is_empty() {
            t.push(doubles(51041, &info.noise_profile));
        }
        if let Some(a) = info.active_area {
            t.push(longs(50829, &a));
        }
        t
    };

    // Primera pasada para medir; segunda con las posiciones reales.
    let main_len = ifd(&mut build_main(0, 0), 8).len() as u32;
    let exif_off = 8 + main_len;
    let exif_len = ifd(&mut exif, exif_off).len() as u32;
    let strip_off = (exif_off + exif_len).div_ceil(16) * 16;

    let mut out = Vec::with_capacity(strip_off as usize + raw.len() * 2);
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&ifd(&mut build_main(exif_off, strip_off), 8));
    out.extend_from_slice(&ifd(&mut exif, exif_off));
    out.resize(strip_off as usize, 0);
    for v in raw.iter().take((w * h) as usize) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rd16(b: &[u8], o: usize) -> u16 {
        u16::from_le_bytes([b[o], b[o + 1]])
    }
    fn rd32(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
    }

    /// Lee un IFD: (etiqueta -> (tipo, cuenta, valor u offset)).
    fn read_ifd(b: &[u8], off: usize) -> Vec<(u16, u16, u32, u32)> {
        let n = rd16(b, off) as usize;
        (0..n)
            .map(|i| {
                let e = off + 2 + i * 12;
                (rd16(b, e), rd16(b, e + 2), rd32(b, e + 4), rd32(b, e + 8))
            })
            .collect()
    }

    #[test]
    fn dng_structure() {
        let (w, h) = (64u32, 48u32);
        let raw: Vec<u16> = (0..w * h).map(|i| (i % 1023) as u16).collect();
        let m = [(1, 1), (0, 1), (0, 1), (0, 1), (1, 1), (0, 1), (0, 1), (0, 1), (1, 1)];
        let info = DngInfo {
            make: "Xiaomi".into(),
            model: "Redmi".into(),
            software: "Lente".into(),
            datetime: "2026:12:10 22:00:00".into(),
            orientation_deg: 90,
            cfa: 3,
            black: [64.0, 64.0, 64.0, 64.0],
            white: 1023,
            color1: Some(m),
            color2: Some(m),
            forward1: Some(m),
            forward2: Some(m),
            calib1: None,
            calib2: None,
            illum1: 17,
            illum2: 21,
            neutral: Some([(1000, 2000), (1, 1), (1000, 1600)]),
            noise_profile: vec![1e-5, 1e-6, 1e-5, 1e-6, 1e-5, 1e-6, 1e-5, 1e-6],
            exposure_ns: 10_000_000,
            iso: 200,
            f_number: 1.65,
            focal_mm: 6.0,
            active_area: None,
        };
        let f = write_dng(&raw, w, h, &info);
        assert_eq!(&f[0..4], b"II*\0");
        let tags = read_ifd(&f, rd32(&f, 4) as usize);
        // Ordenadas y sin repetidas.
        for k in 1..tags.len() {
            assert!(tags[k].0 > tags[k - 1].0);
        }
        let get = |id: u16| tags.iter().find(|t| t.0 == id).copied().unwrap();
        assert_eq!(get(256).3, w);
        assert_eq!(get(257).3, h);
        assert_eq!(get(262).3 & 0xFFFF, 32803);
        assert_eq!(get(274).3 & 0xFFFF, 6);
        assert_eq!(get(33422).3.to_le_bytes(), [2, 1, 1, 0]);
        let strip = get(273).3 as usize;
        assert_eq!(get(279).3, w * h * 2);
        assert_eq!(rd16(&f, strip + 2 * 100), raw[100]);
        assert_eq!(f.len(), strip + (w * h * 2) as usize);
        // La matriz de color apunta dentro del archivo y empieza en 1/1.
        let cm = get(50721);
        assert_eq!((cm.1, cm.2), (SRATIONAL, 9));
        assert_eq!((rd32(&f, cm.3 as usize), rd32(&f, cm.3 as usize + 4)), (1, 1));
        // EXIF con ISO.
        let exif = read_ifd(&f, get(34665).3 as usize);
        assert_eq!(exif.iter().find(|t| t.0 == 34855).unwrap().3 & 0xFFFF, 200);
        let _ = DOUBLE;
    }
}
