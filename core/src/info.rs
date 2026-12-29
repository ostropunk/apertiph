//! What the info panel shows about a picture: file facts and what the camera recorded.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use exif::{In, Tag, Value};

#[derive(Clone, Debug, Default)]
pub struct PictureInfo {
    /// (name, value), in the order they are shown.
    pub fields: Vec<(String, String)>,
}

impl PictureInfo {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|(field_name, _)| field_name == name).map(|(_, value)| value.as_str())
    }

    pub fn push_if_known(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.fields.push((name.to_string(), value));
        }
    }

    pub fn insert_after(&mut self, after: &str, name: &str, value: impl Into<String>) {
        let index = self
            .fields
            .iter()
            .position(|(field_name, _)| field_name == after)
            .map_or(self.fields.len(), |i| i + 1);
        self.fields.insert(index, (name.to_string(), value.into()));
    }
}

/// File facts and EXIF. Never fails: what can't be read is left out.
pub fn read(path: &Path) -> PictureInfo {
    let mut info = PictureInfo::default();
    info.push_if_known("name", crate::fsx::name_of(path));
    info.push_if_known(
        "folder",
        path.parent().map(|folder| folder.display().to_string()).unwrap_or_default(),
    );
    if let Ok(metadata) = std::fs::metadata(path) {
        info.push_if_known("size", format_file_size(metadata.len()));
        let modified = Some(crate::library::mtime_of(&metadata)).filter(|&seconds| seconds > 0);
        info.push_if_known("modified", modified.and_then(format_local_time).unwrap_or_default());
    }
    let Some(exif) = read_exif(path) else {
        // RAWs the EXIF reader can't read (RAF, CR3…): LibRaw gives these.
        if let Some(facts) = crate::raw::is_raw(path).then(|| crate::raw::read_facts(path)).flatten() {
            push_raw_facts(&mut info, &facts);
        }
        return info;
    };
    let field = |tag| exif.get_field(tag, In::PRIMARY).map(|field| &field.value);

    if let Some(date_value) = field(Tag::DateTimeOriginal).or_else(|| field(Tag::DateTime)) {
        info.push_if_known("taken", format_date(date_value));
    }
    info.push_if_known("camera", camera_of(&exif).unwrap_or_default());
    info.push_if_known("lens", field(Tag::LensModel).map(ascii_text).unwrap_or_default());
    if let Some(seconds) = field(Tag::ExposureTime).and_then(first_rational).filter(|&seconds| seconds > 0.0)
    {
        info.push_if_known("exposure", format_exposure(seconds));
    }
    if let Some(f_number) = field(Tag::FNumber).and_then(first_rational) {
        info.push_if_known("aperture", format!("f/{}", format_number(f_number, 1)));
    }
    if let Some(iso) = field(Tag::PhotographicSensitivity).and_then(|value| value.get_uint(0)) {
        info.push_if_known("iso", iso.to_string());
    }
    if let Some(focal_length) = field(Tag::FocalLength).and_then(first_rational) {
        info.push_if_known("focal_length", format!("{} mm", format_number(focal_length, 1)));
    }
    if let Some(coordinates) = coordinates_of(&exif) {
        info.push_if_known("place", format_coordinates(coordinates));
    }
    info
}

/// Latitude and longitude in degrees; south and west are below zero.
pub type Coordinates = (f64, f64);

/// What the camera recorded and Apertiph uses for file names and the library's dates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CameraFacts {
    /// When it was taken: Unix seconds (camera time read as local time).
    pub taken_at: Option<i64>,
    /// Where it was taken.
    pub coordinates: Option<Coordinates>,
    pub camera: Option<String>,
}

/// A picture's date, coordinates and camera, from its EXIF. For a RAW, LibRaw gives the date and camera
/// if the EXIF lacks them or can't be read (RAF, CR3…).
pub fn camera_facts(path: &Path) -> CameraFacts {
    let mut camera_facts = match read_exif(path) {
        Some(exif) => CameraFacts {
            taken_at: taken_at_of(&exif),
            coordinates: coordinates_of(&exif),
            camera: camera_of(&exif),
        },
        None => CameraFacts::default(),
    };
    let is_incomplete = camera_facts.taken_at.is_none() || camera_facts.camera.is_none();
    if is_incomplete && crate::raw::is_raw(path) {
        if let Some(raw_facts) = crate::raw::read_facts(path) {
            camera_facts.taken_at = camera_facts.taken_at.or(raw_facts.taken_at);
            camera_facts.camera = camera_facts.camera.or_else(|| {
                Some(camera_name(&raw_facts.make, &raw_facts.model)).filter(|camera| !camera.is_empty())
            });
        }
    }
    camera_facts
}

/// The file's EXIF. None if it has none, or none that the reader can read.
pub fn read_exif(path: &Path) -> Option<exif::Exif> {
    let file = File::open(path).ok()?;
    exif::Reader::new().read_from_container(&mut BufReader::new(file)).ok()
}

fn taken_at_of(exif: &exif::Exif) -> Option<i64> {
    let field = |tag| exif.get_field(tag, In::PRIMARY);
    let date_field = field(Tag::DateTimeOriginal).or_else(|| field(Tag::DateTime))?;
    let Value::Ascii(parts) = &date_field.value else { return None };
    let date = exif::DateTime::from_ascii(parts.first()?).ok()?;
    let (second, minute, hour) = (f64::from(date.second), i32::from(date.minute), i32::from(date.hour));
    let time = glib::DateTime::from_local(
        i32::from(date.year),
        i32::from(date.month),
        i32::from(date.day),
        hour,
        minute,
        second,
    );
    time.ok().map(|time| time.to_unix())
}

fn coordinates_of(exif: &exif::Exif) -> Option<Coordinates> {
    let field = |tag| exif.get_field(tag, In::PRIMARY).map(|field| &field.value);
    let latitude = field(Tag::GPSLatitude).and_then(degrees)?;
    let longitude = field(Tag::GPSLongitude).and_then(degrees)?;
    let is_south =
        field(Tag::GPSLatitudeRef).map(ascii_text).is_some_and(|reference| reference.starts_with('S'));
    let is_west =
        field(Tag::GPSLongitudeRef).map(ascii_text).is_some_and(|reference| reference.starts_with('W'));
    Some((if is_south { -latitude } else { latitude }, if is_west { -longitude } else { longitude }))
}

fn camera_of(exif: &exif::Exif) -> Option<String> {
    let text_of =
        |tag| exif.get_field(tag, In::PRIMARY).map(|field| ascii_text(&field.value)).unwrap_or_default();
    Some(camera_name(&text_of(Tag::Make), &text_of(Tag::Model))).filter(|camera| !camera.is_empty())
}

fn push_raw_facts(info: &mut PictureInfo, facts: &crate::raw::RawFacts) {
    info.push_if_known("taken", facts.taken_at.and_then(format_local_time).unwrap_or_default());
    info.push_if_known("camera", camera_name(&facts.make, &facts.model));
    if let Some(seconds) = facts.exposure_seconds {
        info.push_if_known("exposure", format_exposure(f64::from(seconds)));
    }
    if let Some(aperture) = facts.aperture {
        info.push_if_known("aperture", format!("f/{}", format_number(f64::from(aperture), 1)));
    }
    if let Some(iso) = facts.iso {
        info.push_if_known("iso", format!("{}", iso.round()));
    }
    if let Some(focal_length) = facts.focal_length {
        info.push_if_known("focal_length", format!("{} mm", format_number(f64::from(focal_length), 1)));
    }
}

/// Unix seconds as the local "2024-05-01 14:03".
fn format_local_time(seconds: i64) -> Option<String> {
    let time = glib::DateTime::from_unix_local(seconds).ok()?;
    time.format("%Y-%m-%d %H:%M").ok().map(|text| text.to_string())
}

/// An exposure time in seconds: "1/250 s", "0.8 s", "2 s". From 0.3 s it is a decimal number, as on a camera: 1/N
/// with a whole N can be far from the true time.
fn format_exposure(seconds: f64) -> String {
    if seconds < 0.3 {
        format!("1/{} s", (1.0 / seconds).round())
    } else {
        format!("{} s", format_number(seconds, 1))
    }
}

pub fn format_file_size(bytes: u64) -> String {
    if bytes < 1000 {
        return tn!("info.bytes", bytes);
    }
    let mut amount = bytes as f64;
    for unit in ["kB", "MB", "GB", "TB"] {
        amount /= 1000.0;
        if amount < 999.95 {
            return crate::lang::decimal(format!("{amount:.1} {unit}"));
        }
    }
    crate::lang::decimal(format!("{amount:.1} TB"))
}

fn format_number(number: f64, decimals: usize) -> String {
    let text = format!("{number:.decimals$}");
    let text =
        if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text };
    crate::lang::decimal(text)
}

fn ascii_text(value: &Value) -> String {
    match value {
        Value::Ascii(parts) => parts
            .first()
            .map(|bytes| String::from_utf8_lossy(bytes).trim_end_matches('\0').trim().to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn first_rational(value: &Value) -> Option<f64> {
    match value {
        Value::Rational(rationals) => rationals
            .first()
            .filter(|rational| rational.denom != 0)
            .map(|rational| rational.num as f64 / rational.denom as f64),
        _ => None,
    }
}

fn degrees(value: &Value) -> Option<f64> {
    match value {
        Value::Rational(rationals)
            if rationals.len() >= 3 && rationals.iter().all(|rational| rational.denom != 0) =>
        {
            let parts: Vec<f64> =
                rationals.iter().map(|rational| rational.num as f64 / rational.denom as f64).collect();
            Some(parts[0] + parts[1] / 60.0 + parts[2] / 3600.0)
        }
        _ => None,
    }
}

/// "2024:05:01 14:03:22" → "2024-05-01 14:03".
fn format_date(value: &Value) -> String {
    let text = ascii_text(value);
    match exif::DateTime::from_ascii(text.as_bytes()) {
        Ok(date) => {
            format!("{:04}-{:02}-{:02} {:02}:{:02}", date.year, date.month, date.day, date.hour, date.minute)
        }
        Err(_) => text,
    }
}

fn camera_name(make: &str, model: &str) -> String {
    if model.to_lowercase().starts_with(&make.to_lowercase()) {
        model.to_string()
    } else {
        format!("{make} {model}").trim().to_string()
    }
}

fn format_coordinates((latitude, longitude): Coordinates) -> String {
    let (latitude_letter, longitude_letter) =
        (if latitude < 0.0 { "S" } else { "N" }, if longitude < 0.0 { "W" } else { "E" });
    format!("{:.5}° {latitude_letter}, {:.5}° {longitude_letter}", latitude.abs(), longitude.abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::tests::{red_and_blue_halves, write_jpeg_with_exif};
    use crate::testutil::TempDir;
    use exif::{Field, Rational};

    #[test]
    fn long_exposures_are_decimal_numbers() {
        let exposures = [0.004, 0.25, 0.3, 0.4, 0.5, 0.8, 1.0, 2.5].map(format_exposure);
        assert_eq!(exposures, ["1/250 s", "1/4 s", "0.3 s", "0.4 s", "0.5 s", "0.8 s", "1 s", "2.5 s"]);
    }

    #[test]
    fn file_sizes() {
        assert_eq!(format_file_size(999), "999 bytes");
        assert_eq!(format_file_size(1000), "1.0 kB");
        assert_eq!(format_file_size(2_400_000), "2.4 MB");
        assert_eq!(format_file_size(999_999), "1.0 MB");
    }

    #[test]
    fn camera_names() {
        assert_eq!(camera_name("Canon", "Canon EOS R6"), "Canon EOS R6");
        assert_eq!(camera_name("FUJIFILM", "X-T4"), "FUJIFILM X-T4");
        assert_eq!(camera_name("", ""), "");
    }

    #[test]
    fn plain_file() {
        let temp_dir = TempDir::new("info-plain");
        let path = temp_dir.path().join("a.png");
        red_and_blue_halves().save(&path).unwrap();
        let info = read(&path);
        assert_eq!(info.get("name"), Some("a.png"));
        assert!(info.get("size").unwrap().ends_with("bytes"));
        assert!(info.get("modified").is_some());
        assert_eq!(info.get("camera"), None);
    }

    #[test]
    fn exif_fields() {
        let temp_dir = TempDir::new("info-exif");
        let path = temp_dir.path().join("cam.jpg");
        let field = |tag, value| Field { tag, ifd_num: In::PRIMARY, value };
        let rational = |num, denom| Rational { num, denom };
        let ascii = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
        write_jpeg_with_exif(
            &path,
            &red_and_blue_halves(),
            &[
                field(Tag::Make, ascii("Canon")),
                field(Tag::Model, ascii("Canon EOS R6")),
                field(Tag::DateTimeOriginal, ascii("2024:05:01 14:03:22")),
                field(Tag::ExposureTime, Value::Rational(vec![rational(1, 250)])),
                field(Tag::FNumber, Value::Rational(vec![rational(28, 10)])),
                field(Tag::PhotographicSensitivity, Value::Short(vec![400])),
                field(Tag::FocalLength, Value::Rational(vec![rational(35, 1)])),
                field(Tag::GPSLatitudeRef, ascii("N")),
                field(
                    Tag::GPSLatitude,
                    Value::Rational(vec![rational(48, 1), rational(51, 1), rational(296, 10)]),
                ),
                field(Tag::GPSLongitudeRef, ascii("E")),
                field(
                    Tag::GPSLongitude,
                    Value::Rational(vec![rational(2, 1), rational(17, 1), rational(402, 10)]),
                ),
            ],
        );
        let info = read(&path);
        assert_eq!(info.get("camera"), Some("Canon EOS R6"));
        assert_eq!(info.get("taken"), Some("2024-05-01 14:03"));
        assert_eq!(info.get("exposure"), Some("1/250 s"));
        assert_eq!(info.get("aperture"), Some("f/2.8"));
        assert_eq!(info.get("iso"), Some("400"));
        assert_eq!(info.get("focal_length"), Some("35 mm"));
        assert_eq!(info.get("place"), Some("48.85822° N, 2.29450° E"));
    }
}
