//! Escribe un bloque EXIF mínimo (orientación, equipo, fecha y exposición) para las fotos que
//! procesa la app (las del apilado). Las fotos JPEG del hardware ya traen su propio EXIF.

#[derive(Clone, Debug, Default)]
pub struct ExifInfo {
    pub make: String,
    pub model: String,
    pub software: String,
    /// "AAAA:MM:DD HH:MM:SS"
    pub datetime: String,
    /// Grados en sentido horario para ver la foto derecha (0, 90, 180, 270).
    pub orientation_deg: i32,
    pub exposure_ns: Option<i64>,
    pub iso: Option<i32>,
    pub f_number: Option<f32>,
    pub focal_mm: Option<f32>,
}

const ASCII: u16 = 2;
const SHORT: u16 = 3;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;
const UNDEFINED: u16 = 7;

struct Entry {
    tag: u16,
    typ: u16,
    count: u32,
    data: Vec<u8>,
}

fn ascii(tag: u16, s: &str) -> Entry {
    let mut data: Vec<u8> = s.bytes().filter(|b| b.is_ascii() && *b != 0).collect();
    data.push(0);
    Entry { tag, typ: ASCII, count: data.len() as u32, data }
}

fn short(tag: u16, v: u16) -> Entry {
    Entry { tag, typ: SHORT, count: 1, data: v.to_be_bytes().to_vec() }
}

fn long(tag: u16, v: u32) -> Entry {
    Entry { tag, typ: LONG, count: 1, data: v.to_be_bytes().to_vec() }
}

fn rational(tag: u16, num: u32, den: u32) -> Entry {
    let mut data = num.to_be_bytes().to_vec();
    data.extend_from_slice(&den.max(1).to_be_bytes());
    Entry { tag, typ: RATIONAL, count: 1, data }
}

/// Convierte el ángulo de giro a la etiqueta Orientation de EXIF.
pub fn orientation_tag(deg: i32) -> u16 {
    match deg.rem_euclid(360) {
        90 => 6,
        180 => 3,
        270 => 8,
        _ => 1,
    }
}

/// Construye un IFD (entradas + zona de datos) que empezará en `offset` dentro del TIFF.
fn build_ifd(entries: &mut [Entry], offset: u32) -> Vec<u8> {
    entries.sort_by_key(|e| e.tag);
    let n = entries.len();
    let mut out = Vec::new();
    let mut data_area = Vec::new();
    let data_start = offset + 2 + 12 * n as u32 + 4;
    out.extend_from_slice(&(n as u16).to_be_bytes());
    for e in entries.iter() {
        out.extend_from_slice(&e.tag.to_be_bytes());
        out.extend_from_slice(&e.typ.to_be_bytes());
        out.extend_from_slice(&e.count.to_be_bytes());
        if e.data.len() <= 4 {
            let mut v = e.data.clone();
            v.resize(4, 0);
            out.extend_from_slice(&v);
        } else {
            let off = data_start + data_area.len() as u32;
            out.extend_from_slice(&off.to_be_bytes());
            data_area.extend_from_slice(&e.data);
            if data_area.len() % 2 == 1 {
                data_area.push(0);
            }
        }
    }
    out.extend_from_slice(&0u32.to_be_bytes()); // no hay IFD siguiente
    out.extend_from_slice(&data_area);
    out
}

/// Bloque APP1 completo (marcador incluido).
pub fn build_app1(info: &ExifInfo) -> Vec<u8> {
    let mut exif_entries = vec![Entry {
        tag: 0x9000,
        typ: UNDEFINED,
        count: 4,
        data: b"0232".to_vec(),
    }];
    if !info.datetime.is_empty() {
        exif_entries.push(ascii(0x9003, &info.datetime));
        exif_entries.push(ascii(0x9004, &info.datetime));
    }
    if let Some(ns) = info.exposure_ns.filter(|v| *v > 0) {
        // Fracción con denominador fijo de 1,000,000 (microsegundos), simplificada si es 1/x exacto.
        let us = ((ns as f64) / 1000.0).round().max(1.0) as u64;
        if us < 1_000_000 && 1_000_000 % us == 0 {
            exif_entries.push(rational(0x829A, 1, (1_000_000 / us) as u32));
        } else {
            exif_entries.push(rational(0x829A, us.min(u32::MAX as u64) as u32, 1_000_000));
        }
    }
    if let Some(f) = info.f_number.filter(|v| *v > 0.0) {
        exif_entries.push(rational(0x829D, (f * 100.0).round() as u32, 100));
    }
    if let Some(iso) = info.iso.filter(|v| *v > 0) {
        exif_entries.push(short(0x8827, iso.min(65535) as u16));
    }
    if let Some(fl) = info.focal_mm.filter(|v| *v > 0.0) {
        exif_entries.push(rational(0x920A, (fl * 100.0).round() as u32, 100));
    }

    let mut ifd0 = vec![short(0x0112, orientation_tag(info.orientation_deg))];
    if !info.make.is_empty() {
        ifd0.push(ascii(0x010F, &info.make));
    }
    if !info.model.is_empty() {
        ifd0.push(ascii(0x0110, &info.model));
    }
    if !info.software.is_empty() {
        ifd0.push(ascii(0x0131, &info.software));
    }
    if !info.datetime.is_empty() {
        ifd0.push(ascii(0x0132, &info.datetime));
    }
    ifd0.push(long(0x8769, 0)); // se corrige abajo
    let ifd0_len = build_ifd(&mut ifd0, 8).len() as u32;
    let exif_offset = 8 + ifd0_len;
    for e in ifd0.iter_mut() {
        if e.tag == 0x8769 {
            e.data = exif_offset.to_be_bytes().to_vec();
        }
    }
    let ifd0_bytes = build_ifd(&mut ifd0, 8);
    let exif_bytes = build_ifd(&mut exif_entries, exif_offset);

    let mut tiff = Vec::with_capacity(8 + ifd0_bytes.len() + exif_bytes.len());
    tiff.extend_from_slice(b"MM");
    tiff.extend_from_slice(&42u16.to_be_bytes());
    tiff.extend_from_slice(&8u32.to_be_bytes());
    tiff.extend_from_slice(&ifd0_bytes);
    tiff.extend_from_slice(&exif_bytes);

    let mut app1 = Vec::with_capacity(tiff.len() + 10);
    app1.extend_from_slice(&[0xFF, 0xE1]);
    let len = (2 + 6 + tiff.len()) as u16;
    app1.extend_from_slice(&len.to_be_bytes());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    app1
}

/// Inserta el EXIF en un JPEG que no tiene. Si el JPEG no es válido, lo regresa igual.
pub fn insert_exif(jpeg: &[u8], info: &ExifInfo) -> Vec<u8> {
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return jpeg.to_vec();
    }
    let app1 = build_app1(info);
    // Después de SOI y, si existe, después de APP0 (JFIF).
    let mut pos = 2;
    if jpeg.len() > 6 && jpeg[2] == 0xFF && jpeg[3] == 0xE0 {
        let seg_len = u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize;
        if 4 + seg_len <= jpeg.len() {
            pos = 4 + seg_len;
        }
    }
    let mut out = Vec::with_capacity(jpeg.len() + app1.len());
    out.extend_from_slice(&jpeg[..pos]);
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg[pos..]);
    out
}

/// Lee la etiqueta Orientation (para pruebas y para no duplicar EXIF).
pub fn read_orientation(jpeg: &[u8]) -> Option<u16> {
    let mut i = 2;
    while i + 4 <= jpeg.len() {
        if jpeg[i] != 0xFF {
            return None;
        }
        let marker = jpeg[i + 1];
        let len = u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]) as usize;
        if marker == 0xE1 && jpeg.get(i + 4..i + 10) == Some(b"Exif\0\0") {
            let t = &jpeg[i + 10..i + 2 + len];
            let be = &t[0..2] == b"MM";
            let rd16 = |o: usize| {
                let b = [t[o], t[o + 1]];
                if be { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) }
            };
            let rd32 = |o: usize| {
                let b = [t[o], t[o + 1], t[o + 2], t[o + 3]];
                if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
            };
            let ifd = rd32(4) as usize;
            let n = rd16(ifd) as usize;
            for k in 0..n {
                let e = ifd + 2 + 12 * k;
                if rd16(e) == 0x0112 {
                    return Some(rd16(e + 8));
                }
            }
            return None;
        }
        if marker == 0xDA {
            return None;
        }
        i += 2 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_roundtrip() {
        // JPEG falso mínimo: SOI, APP0 de 16 bytes, EOI.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpeg.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        for (deg, tag) in [(0, 1), (90, 6), (180, 3), (270, 8), (-90, 8)] {
            let info = ExifInfo {
                make: "Xiaomi".into(),
                model: "Redmi Note 13 Pro 5G".into(),
                software: "Lente".into(),
                datetime: "2026:12:10 21:30:00".into(),
                orientation_deg: deg,
                exposure_ns: Some(1_000_000_000 / 250),
                iso: Some(100),
                f_number: Some(1.65),
                focal_mm: Some(6.0),
            };
            let out = insert_exif(&jpeg, &info);
            assert_eq!(read_orientation(&out), Some(tag), "grados {deg}");
            // El APP0 sigue primero y el archivo termina igual.
            assert_eq!(&out[2..4], &[0xFF, 0xE0]);
            assert_eq!(&out[out.len() - 2..], &[0xFF, 0xD9]);
        }
    }
}
