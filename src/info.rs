//! What the info panel shows about a picture: file facts and what the camera recorded.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use exif::{In, Tag, Value};
use gtk::glib;

#[derive(Clone, Debug, Default)]
pub struct Info {
    /// (name, value), in the order shown.
    pub fields: Vec<(String, String)>,
}

impl Info {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn push(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.fields.push((name.to_string(), value));
        }
    }

    pub fn insert_after(&mut self, after: &str, name: &str, value: impl Into<String>) {
        let i = self.fields.iter().position(|(k, _)| k == after).map_or(self.fields.len(), |i| i + 1);
        self.fields.insert(i, (name.to_string(), value.into()));
    }
}

/// File facts and EXIF. Never fails: what can't be read is left out.
pub fn read(path: &Path) -> Info {
    let mut info = Info::default();
    info.push("name", crate::fsx::name_of(path));
    info.push("folder", path.parent().map(|p| p.display().to_string()).unwrap_or_default());
    if let Ok(meta) = std::fs::metadata(path) {
        info.push("size", human_size(meta.len()));
        let modified = Some(crate::library::mtime_of(&meta)).filter(|&s| s > 0);
        info.push("modified", modified.and_then(local_time).unwrap_or_default());
    }
    let Some(ex) = exif_of(path) else {
        // RAWs the EXIF reader doesn't know (RAF, CR3…): what LibRaw reads.
        if let Some(f) = crate::raw::is_raw(path).then(|| crate::raw::facts(path)).flatten() {
            raw_facts(&mut info, &f);
        }
        return info;
    };
    let field = |tag| ex.get_field(tag, In::PRIMARY).map(|f| &f.value);

    if let Some(v) = field(Tag::DateTimeOriginal).or_else(|| field(Tag::DateTime)) {
        info.push("taken", date(v));
    }
    info.push("camera", camera_of(&ex).unwrap_or_default());
    info.push("lens", field(Tag::LensModel).map(ascii).unwrap_or_default());
    if let Some(s) = field(Tag::ExposureTime).and_then(rational).filter(|&s| s > 0.0) {
        info.push("exposure", exposure(s));
    }
    if let Some(f) = field(Tag::FNumber).and_then(rational) {
        info.push("aperture", format!("f/{}", trim(f, 1)));
    }
    if let Some(iso) = field(Tag::PhotographicSensitivity).and_then(|v| v.get_uint(0)) {
        info.push("iso", iso.to_string());
    }
    if let Some(mm) = field(Tag::FocalLength).and_then(rational) {
        info.push("focal_length", format!("{} mm", trim(mm, 1)));
    }
    if let Some(position) = position_of(&ex) {
        info.push("place", place(position));
    }
    info
}

/// Latitude, longitude.
pub type Position = (f64, f64);

/// What the camera recorded that Apertiph goes by (names, the library's dates), read once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shot {
    /// When it was taken: Unix seconds (camera time read as local time).
    pub taken: Option<i64>,
    /// Latitude, longitude; south and west below zero.
    pub position: Option<Position>,
    pub camera: Option<String>,
}

/// A picture's date, position and camera: from its EXIF, LibRaw's for RAWs filling in what that
/// lacks (RAF, CR3… it doesn't read at all).
pub fn shot(path: &Path) -> Shot {
    let mut shot = match exif_of(path) {
        Some(ex) => Shot { taken: taken_of(&ex), position: position_of(&ex), camera: camera_of(&ex) },
        None => Shot::default(),
    };
    let lacking = shot.taken.is_none() || shot.camera.is_none();
    if lacking && crate::raw::is_raw(path) {
        if let Some(f) = crate::raw::facts(path) {
            shot.taken = shot.taken.or(f.taken);
            shot.camera = shot.camera.or_else(|| Some(camera(&f.make, &f.model)).filter(|c| !c.is_empty()));
        }
    }
    shot
}

/// The file's EXIF, if it has any the reader knows.
pub fn exif_of(path: &Path) -> Option<exif::Exif> {
    let file = File::open(path).ok()?;
    exif::Reader::new().read_from_container(&mut BufReader::new(file)).ok()
}

fn taken_of(ex: &exif::Exif) -> Option<i64> {
    let field = |tag| ex.get_field(tag, In::PRIMARY);
    let f = field(Tag::DateTimeOriginal).or_else(|| field(Tag::DateTime))?;
    let Value::Ascii(parts) = &f.value else { return None };
    let d = exif::DateTime::from_ascii(parts.first()?).ok()?;
    let (s, m, h) = (f64::from(d.second), i32::from(d.minute), i32::from(d.hour));
    let t = glib::DateTime::from_local(i32::from(d.year), i32::from(d.month), i32::from(d.day), h, m, s);
    t.ok().map(|t| t.to_unix())
}

fn position_of(ex: &exif::Exif) -> Option<Position> {
    let field = |tag| ex.get_field(tag, In::PRIMARY).map(|f| &f.value);
    let lat = field(Tag::GPSLatitude).and_then(degrees)?;
    let lon = field(Tag::GPSLongitude).and_then(degrees)?;
    let south = field(Tag::GPSLatitudeRef).map(ascii).is_some_and(|r| r.starts_with('S'));
    let west = field(Tag::GPSLongitudeRef).map(ascii).is_some_and(|r| r.starts_with('W'));
    Some((if south { -lat } else { lat }, if west { -lon } else { lon }))
}

fn camera_of(ex: &exif::Exif) -> Option<String> {
    let field = |tag| ex.get_field(tag, In::PRIMARY).map(|f| ascii(&f.value)).unwrap_or_default();
    Some(camera(&field(Tag::Make), &field(Tag::Model))).filter(|c| !c.is_empty())
}

fn raw_facts(info: &mut Info, f: &crate::raw::Facts) {
    info.push("taken", f.taken.and_then(local_time).unwrap_or_default());
    info.push("camera", camera(&f.make, &f.model));
    if let Some(s) = f.shutter {
        info.push("exposure", exposure(f64::from(s)));
    }
    if let Some(a) = f.aperture {
        info.push("aperture", format!("f/{}", trim(f64::from(a), 1)));
    }
    if let Some(iso) = f.iso {
        info.push("iso", format!("{}", iso.round()));
    }
    if let Some(mm) = f.focal {
        info.push("focal_length", format!("{} mm", trim(f64::from(mm), 1)));
    }
}

/// Unix seconds as the local "2024-05-01 14:03".
fn local_time(secs: i64) -> Option<String> {
    let t = glib::DateTime::from_unix_local(secs).ok()?;
    t.format("%Y-%m-%d %H:%M").ok().map(|s| s.to_string())
}

/// An exposure time in seconds: "1/250 s", "2 s".
fn exposure(s: f64) -> String {
    if s < 1.0 { format!("1/{} s", (1.0 / s).round()) } else { format!("{} s", trim(s, 1)) }
}

pub fn human_size(bytes: u64) -> String {
    if bytes < 1000 {
        return tn!("info.bytes", bytes);
    }
    let mut v = bytes as f64;
    for unit in ["kB", "MB", "GB", "TB"] {
        v /= 1000.0;
        if v < 999.95 {
            return crate::lang::decimal(format!("{v:.1} {unit}"));
        }
    }
    crate::lang::decimal(format!("{v:.1} TB"))
}

fn trim(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    crate::lang::decimal(s)
}

fn ascii(v: &Value) -> String {
    match v {
        Value::Ascii(parts) => parts
            .first()
            .map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').trim().to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn rational(v: &Value) -> Option<f64> {
    match v {
        Value::Rational(r) => r.first().filter(|r| r.denom != 0).map(|r| r.num as f64 / r.denom as f64),
        _ => None,
    }
}

fn degrees(v: &Value) -> Option<f64> {
    match v {
        Value::Rational(r) if r.len() >= 3 && r.iter().all(|r| r.denom != 0) => {
            let p: Vec<f64> = r.iter().map(|r| r.num as f64 / r.denom as f64).collect();
            Some(p[0] + p[1] / 60.0 + p[2] / 3600.0)
        }
        _ => None,
    }
}

/// "2024:05:01 14:03:22" → "2024-05-01 14:03".
fn date(v: &Value) -> String {
    let s = ascii(v);
    match exif::DateTime::from_ascii(s.as_bytes()) {
        Ok(d) => format!("{:04}-{:02}-{:02} {:02}:{:02}", d.year, d.month, d.day, d.hour, d.minute),
        Err(_) => s,
    }
}

fn camera(make: &str, model: &str) -> String {
    if model.to_lowercase().starts_with(&make.to_lowercase()) {
        model.to_string()
    } else {
        format!("{make} {model}").trim().to_string()
    }
}

fn place((lat, lon): Position) -> String {
    let (ns, ew) = (if lat < 0.0 { "S" } else { "N" }, if lon < 0.0 { "W" } else { "E" });
    format!("{:.5}° {ns}, {:.5}° {ew}", lat.abs(), lon.abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::{halves, jpeg_with_exif};
    use crate::testutil::TempDir;
    use exif::{Field, Rational};

    #[test]
    fn sizes() {
        assert_eq!(human_size(999), "999 bytes");
        assert_eq!(human_size(1000), "1.0 kB");
        assert_eq!(human_size(2_400_000), "2.4 MB");
        assert_eq!(human_size(999_999), "1.0 MB");
    }

    #[test]
    fn camera_names() {
        assert_eq!(camera("Canon", "Canon EOS R6"), "Canon EOS R6");
        assert_eq!(camera("FUJIFILM", "X-T4"), "FUJIFILM X-T4");
        assert_eq!(camera("", ""), "");
    }

    #[test]
    fn plain_file() {
        let d = TempDir::new("info-plain");
        let p = d.path().join("a.png");
        halves().save(&p).unwrap();
        let i = read(&p);
        assert_eq!(i.get("name"), Some("a.png"));
        assert!(i.get("size").unwrap().ends_with("bytes"));
        assert!(i.get("modified").is_some());
        assert_eq!(i.get("camera"), None);
    }

    #[test]
    fn exif_fields() {
        let d = TempDir::new("info-exif");
        let p = d.path().join("cam.jpg");
        let f = |tag, value| Field { tag, ifd_num: In::PRIMARY, value };
        let r = |num, denom| Rational { num, denom };
        let s = |t: &str| Value::Ascii(vec![t.as_bytes().to_vec()]);
        jpeg_with_exif(
            &p,
            &halves(),
            &[
                f(Tag::Make, s("Canon")),
                f(Tag::Model, s("Canon EOS R6")),
                f(Tag::DateTimeOriginal, s("2024:05:01 14:03:22")),
                f(Tag::ExposureTime, Value::Rational(vec![r(1, 250)])),
                f(Tag::FNumber, Value::Rational(vec![r(28, 10)])),
                f(Tag::PhotographicSensitivity, Value::Short(vec![400])),
                f(Tag::FocalLength, Value::Rational(vec![r(35, 1)])),
                f(Tag::GPSLatitudeRef, s("N")),
                f(Tag::GPSLatitude, Value::Rational(vec![r(48, 1), r(51, 1), r(296, 10)])),
                f(Tag::GPSLongitudeRef, s("E")),
                f(Tag::GPSLongitude, Value::Rational(vec![r(2, 1), r(17, 1), r(402, 10)])),
            ],
        );
        let i = read(&p);
        assert_eq!(i.get("camera"), Some("Canon EOS R6"));
        assert_eq!(i.get("taken"), Some("2024-05-01 14:03"));
        assert_eq!(i.get("exposure"), Some("1/250 s"));
        assert_eq!(i.get("aperture"), Some("f/2.8"));
        assert_eq!(i.get("iso"), Some("400"));
        assert_eq!(i.get("focal_length"), Some("35 mm"));
        assert_eq!(i.get("place"), Some("48.85822° N, 2.29450° E"));
    }
}
