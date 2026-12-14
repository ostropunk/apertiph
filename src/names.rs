//! Names by a pattern, for renaming, importing and exporting: plain text around tokens.
//!
//! `{date}` (`{date:%Y%m%d}`: any strftime format), `{time}`, `{place}`, `{country}`, `{camera}`,
//! `{name}` (the old name, without its ending), `{n}` (a counter: `{n:3}` three digits). Date and
//! place come from the picture, unless given for all. A token with nothing to fill it is left out,
//! with a separator next to it. The ending is the picture's own (or, when its name lacks it, the
//! one its contents call for). Import and export also take `/`: folders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The tokens, in the order the dialogs offer them: token, its default format.
pub const TOKENS: &[&str] = &["date", "time", "place", "country", "camera", "n", "name"];

const DATE: &str = "%Y-%m-%d";
const TIME: &str = "%H%M%S";
/// What separates parts of a name: one next to a token left empty goes with it.
const SEPARATORS: &[char] = &['_', '-', ' ', '.', ','];

/// What a picture says about itself, for its name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// When it was taken (EXIF), else when the file last changed: Unix seconds.
    pub taken: Option<i64>,
    /// Latitude, longitude (EXIF GPS).
    pub position: Option<(f64, f64)>,
    /// The nearest town and its country code, when looked up.
    pub place: Option<(String, String)>,
    pub camera: Option<String>,
}

/// What the user gave for all the pictures instead of their own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Given {
    pub taken: Option<i64>,
    pub place: Option<String>,
}

/// A picture's facts: its EXIF date, GPS position and camera, else the file's date.
pub fn facts(path: &Path) -> Facts {
    let mut f = Facts { taken: crate::library::taken(path), ..Facts::default() };
    if let Some((position, camera)) = crate::info::position_and_camera(path) {
        f.position = position;
        f.camera = camera;
    }
    if f.taken.is_none() {
        f.taken = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
    }
    f
}

/// Whether `pattern` is usable: its braces closed, its tokens known, a date format valid.
/// The error is the token at fault.
pub fn check(pattern: &str) -> Result<(), String> {
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { return Err(rest[open..].to_string()) };
        let inner = &rest[open + 1..open + close];
        let (token, arg) = inner.split_once(':').map_or((inner, None), |(t, a)| (t, Some(a)));
        let ok = match (token, arg) {
            ("date" | "time", Some(f)) => format_time(0, f).is_some(),
            ("n", Some(w)) => w.parse::<u8>().is_ok_and(|w| (1..=9).contains(&w)),
            (t, None) => TOKENS.contains(&t),
            _ => false,
        };
        if !ok {
            return Err(format!("{{{inner}}}"));
        }
        rest = &rest[open + close + 1..];
    }
    if pattern.trim().is_empty() {
        return Err(String::new());
    }
    Ok(())
}

/// The name (folders, if the pattern has `/`) `path` gets: without its ending. `n` counts from 1;
/// `total` is how many there are (`{n}` gets as many digits as it needs).
pub fn fill(pattern: &str, path: &Path, facts: &Facts, given: &Given, n: usize, total: usize) -> String {
    // Each token's value; one left empty is a NUL here, taken away with a separator after.
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            rest = &rest[open..];
            break;
        };
        let inner = &rest[open + 1..open + close];
        let (token, arg) = inner.split_once(':').map_or((inner, None), |(t, a)| (t, Some(a)));
        let taken = given.taken.or(facts.taken);
        let value = match token {
            "date" => taken.and_then(|t| format_time(t, arg.unwrap_or(DATE))),
            "time" => taken.and_then(|t| format_time(t, arg.unwrap_or(TIME))),
            "place" => given.place.clone().or_else(|| facts.place.as_ref().map(|p| p.0.clone())),
            "country" => facts.place.as_ref().map(|p| p.1.clone()),
            "camera" => facts.camera.clone(),
            "name" => path.file_stem().map(|s| s.to_string_lossy().into_owned()),
            "n" => {
                let width = arg.and_then(|w| w.parse().ok()).unwrap_or(total.max(1).to_string().len());
                Some(format!("{n:0width$}"))
            }
            _ => Some(format!("{{{inner}}}")),
        };
        match value.map(|v| clean(&v)).filter(|v| !v.is_empty()) {
            Some(v) => out.push_str(&v),
            None => out.push('\0'),
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    let parts: Vec<String> = out.split('/').map(tidy).filter(|p| !p.is_empty()).collect();
    let name = parts.join("/");
    if name.is_empty() {
        path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        name
    }
}

/// A token's value as a part of a name: no `/`, no control signs, no leading dot.
fn clean(v: &str) -> String {
    let v: String =
        v.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '-' } else { c }).collect();
    v.trim().trim_start_matches('.').to_string()
}

/// One folder or file name: tokens left empty (NUL) taken out, each with the separator after
/// (else before) it; no separators left at the ends.
fn tidy(part: &str) -> String {
    let mut chars: Vec<char> = part.chars().collect();
    while let Some(i) = chars.iter().position(|&c| c == '\0') {
        chars.remove(i);
        if chars.get(i).is_some_and(|c| SEPARATORS.contains(c)) {
            chars.remove(i);
        } else if i > 0 && SEPARATORS.contains(&chars[i - 1]) {
            chars.remove(i - 1);
        }
    }
    let s: String = chars.into_iter().collect();
    let s = s.trim_matches(|c| SEPARATORS.contains(&c));
    if s == "." || s == ".." { String::new() } else { s.to_string() }
}

fn format_time(secs: i64, format: &str) -> Option<String> {
    let t = gtk::glib::DateTime::from_unix_local(secs).ok()?;
    let s = t.format(format).ok()?.to_string();
    (!s.is_empty()).then_some(s)
}

/// The ending a picture keeps: its own, or (its name lacking one) what its contents call for.
pub fn ending(path: &Path) -> Option<String> {
    crate::folder::repaired_name(path)
        .as_deref()
        .unwrap_or(path)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
}

/// Where each picture goes: `dest` (its own folder, when None) joined with its filled name and
/// ending (`ending`, else its own). Names that would clash with a file already there, or with each other, get " (2)"…;
/// the pictures' own places are free to them (a picture keeping its name stays).
pub fn plan(
    pattern: &str,
    pictures: &[(PathBuf, Facts)],
    given: &Given,
    dest: Option<&Path>,
    ending: Option<&str>,
) -> Vec<(PathBuf, PathBuf)> {
    let own: HashSet<&Path> = pictures.iter().map(|(p, _)| p.as_path()).collect();
    let mut taken: HashSet<PathBuf> = HashSet::new();
    let total = pictures.len();
    pictures
        .iter()
        .enumerate()
        .map(|(i, (from, facts))| {
            let mut name = fill(pattern, from, facts, given, i + 1, total);
            let dir = dest
                .map(Path::to_path_buf)
                .or_else(|| from.parent().map(Path::to_path_buf))
                .unwrap_or_default();
            let ending = ending
                .map(str::to_string)
                .or_else(|| self::ending(from))
                .map(|e| format!(".{e}"))
                .unwrap_or_default();
            // The ending typed too ("trip.jpg"): once.
            if !ending.is_empty()
                && name.len() > ending.len()
                && name.to_lowercase().ends_with(&ending.to_lowercase())
            {
                name.truncate(name.len() - ending.len());
            }
            let mut to = dir.join(format!("{name}{ending}"));
            let mut k = 2;
            // Free: not given to another picture here, and either no file there or this
            // picture itself (renaming in place), never another of the pictures.
            while taken.contains(&to) || (to != *from && (own.contains(to.as_path()) || to.exists())) {
                to = dir.join(format!("{name} ({k}){ending}"));
                k += 1;
            }
            taken.insert(to.clone());
            (from.clone(), to)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn at(y: i32, mo: i32, d: i32, h: i32, mi: i32) -> Option<i64> {
        Some(gtk::glib::DateTime::from_local(y, mo, d, h, mi, 0.0).unwrap().to_unix())
    }

    fn uppsala() -> Facts {
        Facts {
            taken: at(2024, 5, 1, 14, 3),
            position: Some((59.86, 17.64)),
            place: Some(("Uppsala".into(), "SE".into())),
            camera: Some("Pixel 7".into()),
        }
    }

    #[test]
    fn fills_tokens() {
        let p = Path::new("/p/IMG_0001.JPG");
        let g = Given::default();
        let f = uppsala();
        assert_eq!(fill("{date}_{place}_{n}", p, &f, &g, 7, 120), "2024-05-01_Uppsala_007");
        assert_eq!(
            fill("trip-{date:%Y%m%d}-{time}-{name}", p, &f, &g, 1, 1),
            "trip-20240501-140300-IMG_0001"
        );
        assert_eq!(fill("{country} {camera} {n:2}", p, &f, &g, 3, 9), "SE Pixel 7 03");
        assert_eq!(fill("{date:%Y}/{date}_{n}", p, &f, &g, 1, 2), "2024/2024-05-01_1");
        // Given for all: over the picture's own.
        let g = Given { taken: at(1999, 12, 31, 23, 59), place: Some("Home/Away".into()) };
        assert_eq!(fill("{date}_{place}", p, &f, &g, 1, 1), "1999-12-31_Home-Away");
    }

    #[test]
    fn leaves_out_what_is_missing() {
        let p = Path::new("/p/a.jpg");
        let g = Given::default();
        let none = Facts::default();
        assert_eq!(fill("{date}_{place}_{n}", p, &none, &g, 1, 1), "1");
        assert_eq!(fill("{place} - {name}", p, &none, &g, 1, 1), "a");
        assert_eq!(fill("trip_{place}", p, &none, &g, 1, 1), "trip");
        assert_eq!(fill("{place}/{name}", p, &none, &g, 1, 1), "a");
        // Nothing at all: the old name.
        assert_eq!(fill("{place}", p, &none, &g, 1, 1), "a");
    }

    /// Date, camera and position from EXIF (south and west below zero), and the town there.
    #[test]
    fn reads_facts() {
        use exif::{Field, In, Rational, Tag, Value};
        let d = TempDir::new("facts");
        let p = d.path().join("rio.jpg");
        let f = |tag, value| Field { tag, ifd_num: In::PRIMARY, value };
        let r = |num, denom| Rational { num, denom };
        let s = |t: &str| Value::Ascii(vec![t.as_bytes().to_vec()]);
        crate::decode::tests::jpeg_with_exif(
            &p,
            &image::RgbaImage::new(4, 4),
            &[
                f(Tag::Make, s("Canon")),
                f(Tag::Model, s("Canon EOS R6")),
                f(Tag::DateTimeOriginal, s("2024:05:01 14:03:00")),
                f(Tag::GPSLatitudeRef, s("S")),
                f(Tag::GPSLatitude, Value::Rational(vec![r(22, 1), r(54, 1), r(0, 1)])),
                f(Tag::GPSLongitudeRef, s("W")),
                f(Tag::GPSLongitude, Value::Rational(vec![r(43, 1), r(12, 1), r(0, 1)])),
            ],
        );
        let facts = facts(&p);
        assert_eq!(facts.taken, at(2024, 5, 1, 14, 3));
        assert_eq!(facts.camera.as_deref(), Some("Canon EOS R6"));
        let (lat, lon) = facts.position.unwrap();
        assert!((lat + 22.9).abs() < 0.01 && (lon + 43.2).abs() < 0.01, "{lat} {lon}");
        let (town, cc) = crate::places::nearest(lat, lon).unwrap();
        assert_eq!((town.as_str(), cc.as_str()), ("Rio de Janeiro", "BR"));
    }

    #[test]
    fn checks_patterns() {
        assert!(check("{date}_{n:3} {name}").is_ok());
        assert!(check("plain").is_ok());
        assert_eq!(check("{dat}"), Err("{dat}".into()));
        assert_eq!(check("{n:x}"), Err("{n:x}".into()));
        assert!(check("{date").is_err());
        assert!(check("  ").is_err());
    }

    #[test]
    fn plans_without_clashes() {
        let d = TempDir::new("names");
        let pics: Vec<(PathBuf, Facts)> =
            ["b.jpg", "a.png", "c"].iter().map(|n| (d.path().join(n), uppsala())).collect();
        for (p, _) in &pics {
            std::fs::write(p, b"x").unwrap();
        }
        std::fs::write(d.path().join("trip.jpg"), b"x").unwrap();
        let g = Given::default();
        let names = |pattern: &str| -> Vec<String> {
            plan(pattern, &pics, &g, None, None)
                .iter()
                .map(|(_, to)| to.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        // An existing file and each other: " (2)"…; the endings each keeps ("c" has none).
        assert_eq!(names("trip"), ["trip (2).jpg", "trip.png", "trip"]);
        // Keeping its own name is no clash; taking another picture's is.
        assert_eq!(names("{name}"), ["b.jpg", "a.png", "c"]);
        assert_eq!(names("b"), ["b.jpg", "b.png", "b"]);
        assert_eq!(names("a"), ["a.jpg", "a.png", "a"]);
        assert_eq!(names("x.JPG"), ["x.jpg", "x.JPG.png", "x.JPG"]);
        // Into another folder, with folders from the pattern and one ending for all.
        let out = d.path().join("out");
        let to: Vec<PathBuf> =
            plan("{date:%Y}/x", &pics, &g, Some(&out), Some("jpg")).into_iter().map(|(_, t)| t).collect();
        assert_eq!(to, [out.join("2024/x.jpg"), out.join("2024/x (2).jpg"), out.join("2024/x (3).jpg")]);
    }
}
