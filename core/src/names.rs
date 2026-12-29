//! Names by a pattern, for renaming, importing and exporting: plain text around tokens.
//!
//! `{date}` (`{date:%Y%m%d}`: any strftime format), `{time}`, `{place}`, `{country}`, `{camera}`,
//! `{name}` (the old name, without its ending), `{n}` (a counter: `{n:3}` three digits). Date and
//! place come from the picture, unless given for all. A token with nothing to fill it is left out,
//! with a separator next to it. The ending is the picture's own (or, when its name lacks it, the
//! one its contents call for). Import and export also take `/`: folders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::places::PlaceName;

/// The tokens, in the order in which the dialogs offer them.
pub const TOKENS: &[&str] = &["date", "time", "place", "country", "camera", "n", "name"];

const DATE_FORMAT: &str = "%Y-%m-%d";
const TIME_FORMAT: &str = "%H%M%S";
/// What separates the parts of a name. When a token has nothing to fill it, a separator next to it is
/// left out too.
const SEPARATORS: &[char] = &['_', '-', ' ', '.', ','];

/// What a picture says about itself, for its name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PictureFacts {
    /// When it was taken (EXIF), else when the file last changed: Unix seconds.
    pub taken_at: Option<i64>,
    /// Latitude, longitude (EXIF GPS).
    pub coordinates: Option<(f64, f64)>,
    /// The nearest town and its country code. None until it has been looked up.
    pub place: Option<PlaceName>,
    pub camera: Option<String>,
}

/// Facts that the user gave for all the pictures. They replace the pictures' own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FactOverrides {
    pub taken_at: Option<i64>,
    pub place: Option<String>,
}

/// A picture's facts: its EXIF date, GPS position and camera, else the file's date.
pub fn read_facts(path: &Path) -> PictureFacts {
    let camera_facts = crate::info::camera_facts(path);
    let change_time = || {
        std::fs::metadata(path)
            .ok()
            .map(|metadata| crate::library::mtime_of(&metadata))
            .filter(|&seconds| seconds > 0)
    };
    PictureFacts {
        taken_at: camera_facts.taken_at.or_else(change_time),
        coordinates: camera_facts.coordinates,
        place: None,
        camera: camera_facts.camera,
    }
}

/// Whether `pattern` is usable: its braces closed, its tokens known, a date format valid.
/// The error is the token at fault.
pub fn check_pattern(pattern: &str) -> Result<(), String> {
    let mut rest = pattern;
    while let Some(open_brace) = rest.find('{') {
        let Some(close_brace) = rest[open_brace..].find('}') else {
            return Err(rest[open_brace..].to_string());
        };
        let token_text = &rest[open_brace + 1..open_brace + close_brace];
        let (token, argument) = token_text
            .split_once(':')
            .map_or((token_text, None), |(token, argument)| (token, Some(argument)));
        let is_valid = match (token, argument) {
            ("date" | "time", Some(format)) => format_time(0, format).is_some(),
            ("n", Some(width)) => width.parse::<u8>().is_ok_and(|width| (1..=9).contains(&width)),
            (token, None) => TOKENS.contains(&token),
            _ => false,
        };
        if !is_valid {
            return Err(format!("{{{token_text}}}"));
        }
        rest = &rest[open_brace + close_brace + 1..];
    }
    if pattern.trim().is_empty() {
        return Err(String::new());
    }
    Ok(())
}

/// The name that the picture `path` gets, without its ending; with folders, if the pattern has `/`.
/// `number` counts the pictures from 1. `{n}` gets as many digits as `picture_count` has.
pub fn fill_pattern(
    pattern: &str,
    path: &Path,
    facts: &PictureFacts,
    overrides: &FactOverrides,
    number: usize,
    picture_count: usize,
) -> String {
    // A token with nothing to fill it becomes a NUL. `tidy_name_part` takes that away, with a
    // separator next to it.
    let mut filled = String::new();
    let mut rest = pattern;
    while let Some(open_brace) = rest.find('{') {
        filled.push_str(&rest[..open_brace]);
        let Some(close_brace) = rest[open_brace..].find('}') else {
            rest = &rest[open_brace..];
            break;
        };
        let token_text = &rest[open_brace + 1..open_brace + close_brace];
        let (token, argument) = token_text
            .split_once(':')
            .map_or((token_text, None), |(token, argument)| (token, Some(argument)));
        let taken_at = overrides.taken_at.or(facts.taken_at);
        let value = match token {
            "date" => taken_at.and_then(|seconds| format_time(seconds, argument.unwrap_or(DATE_FORMAT))),
            "time" => taken_at.and_then(|seconds| format_time(seconds, argument.unwrap_or(TIME_FORMAT))),
            "place" => {
                overrides.place.clone().or_else(|| facts.place.as_ref().map(|place| place.town.clone()))
            }
            "country" => facts.place.as_ref().map(|place| place.country_code.clone()),
            "camera" => facts.camera.clone(),
            "name" => path.file_stem().map(|stem| stem.to_string_lossy().into_owned()),
            "n" => {
                let width = argument
                    .and_then(|width| width.parse().ok())
                    .unwrap_or(picture_count.max(1).to_string().len());
                Some(format!("{number:0width$}"))
            }
            _ => Some(format!("{{{token_text}}}")),
        };
        match value.map(|value| clean_value(&value)).filter(|value| !value.is_empty()) {
            Some(value) => filled.push_str(&value),
            None => filled.push('\0'),
        }
        rest = &rest[open_brace + close_brace + 1..];
    }
    filled.push_str(rest);
    let parts: Vec<String> = filled.split('/').map(tidy_name_part).filter(|part| !part.is_empty()).collect();
    let name = parts.join("/");
    if name.is_empty() { crate::fsx::stem_of(path) } else { name }
}

/// A token's value as a part of a name: no `/` or `\`, no control characters, no leading dot.
fn clean_value(value: &str) -> String {
    let cleaned: String =
        value
            .chars()
            .map(|character| {
                if character == '/' || character == '\\' || character.is_control() { '-' } else { character }
            })
            .collect();
    cleaned.trim().trim_start_matches('.').to_string()
}

/// One folder or file name, without the empty tokens (NUL): each goes with the separator after it, or
/// else the one before it. No separators are left at the ends.
fn tidy_name_part(part: &str) -> String {
    let mut chars: Vec<char> = part.chars().collect();
    while let Some(index) = chars.iter().position(|&character| character == '\0') {
        chars.remove(index);
        if chars.get(index).is_some_and(|character| SEPARATORS.contains(character)) {
            chars.remove(index);
        } else if index > 0 && SEPARATORS.contains(&chars[index - 1]) {
            chars.remove(index - 1);
        }
    }
    let tidied: String = chars.into_iter().collect();
    let tidied = tidied.trim_matches(|character| SEPARATORS.contains(&character));
    if tidied == "." || tidied == ".." { String::new() } else { tidied.to_string() }
}

fn format_time(seconds: i64, format: &str) -> Option<String> {
    let date_time = glib::DateTime::from_unix_local(seconds).ok()?;
    let text = date_time.format(format).ok()?.to_string();
    (!text.is_empty()).then_some(text)
}

/// The ending a picture keeps: its own, or (its name lacking one) what its contents call for.
pub fn picture_extension(path: &Path) -> Option<String> {
    crate::folder::repaired_path(path)
        .as_deref()
        .unwrap_or(path)
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned())
}

/// Where each picture goes, as (from, to): into `target_folder` (None: the folder it is in), with the
/// name from the pattern and the ending that `new_extension` gives (None: its own). A name gets " (2)",
/// " (3)" and so on if a file, or another of the pictures, has it already. A picture may keep its own
/// name.
pub fn plan_names(
    pattern: &str,
    pictures: &[(PathBuf, PictureFacts)],
    overrides: &FactOverrides,
    target_folder: Option<&Path>,
    new_extension: impl Fn(&Path) -> Option<&'static str>,
) -> Vec<(PathBuf, PathBuf)> {
    let original_paths: HashSet<&Path> = pictures.iter().map(|(path, _)| path.as_path()).collect();
    let mut used_paths: HashSet<PathBuf> = HashSet::new();
    let picture_count = pictures.len();
    pictures
        .iter()
        .enumerate()
        .map(|(index, (from, facts))| {
            let mut name = fill_pattern(pattern, from, facts, overrides, index + 1, picture_count);
            let folder = target_folder
                .map(Path::to_path_buf)
                .or_else(|| from.parent().map(Path::to_path_buf))
                .unwrap_or_default();
            let dotted_extension = new_extension(from)
                .map(str::to_string)
                .or_else(|| self::picture_extension(from))
                .map(|extension| format!(".{extension}"))
                .unwrap_or_default();
            // The user may have typed the ending too ("trip.jpg"): it isn't added again.
            if !dotted_extension.is_empty()
                && name.len() > dotted_extension.len()
                && name.to_lowercase().ends_with(&dotted_extension.to_lowercase())
            {
                name.truncate(name.len() - dotted_extension.len());
            }
            let mut to = folder.join(format!("{name}{dotted_extension}"));
            let mut copy_number = 2;
            // A path is free if no other picture here was given it, and no file has it but this
            // picture. A path that another of the pictures has now is never free.
            while used_paths.contains(&to)
                || (to != *from && (original_paths.contains(to.as_path()) || to.exists()))
            {
                to = folder.join(format!("{name} ({copy_number}){dotted_extension}"));
                copy_number += 1;
            }
            used_paths.insert(to.clone());
            (from.clone(), to)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn unix_time(year: i32, month: i32, day: i32, hour: i32, minute: i32) -> Option<i64> {
        Some(glib::DateTime::from_local(year, month, day, hour, minute, 0.0).unwrap().to_unix())
    }

    fn uppsala_facts() -> PictureFacts {
        PictureFacts {
            taken_at: unix_time(2024, 5, 1, 14, 3),
            coordinates: Some((59.86, 17.64)),
            place: Some(PlaceName { town: "Uppsala".into(), country_code: "SE".into() }),
            camera: Some("Pixel 7".into()),
        }
    }

    #[test]
    fn fills_tokens() {
        let path = Path::new("/p/IMG_0001.JPG");
        let overrides = FactOverrides::default();
        let facts = uppsala_facts();
        assert_eq!(
            fill_pattern("{date}_{place}_{n}", path, &facts, &overrides, 7, 120),
            "2024-05-01_Uppsala_007"
        );
        assert_eq!(
            fill_pattern("trip-{date:%Y%m%d}-{time}-{name}", path, &facts, &overrides, 1, 1),
            "trip-20240501-140300-IMG_0001"
        );
        assert_eq!(fill_pattern("{country} {camera} {n:2}", path, &facts, &overrides, 3, 9), "SE Pixel 7 03");
        assert_eq!(fill_pattern("{date:%Y}/{date}_{n}", path, &facts, &overrides, 1, 2), "2024/2024-05-01_1");
        // Given for all: over the picture's own.
        let overrides =
            FactOverrides { taken_at: unix_time(1999, 12, 31, 23, 59), place: Some("Home/Away".into()) };
        assert_eq!(fill_pattern("{date}_{place}", path, &facts, &overrides, 1, 1), "1999-12-31_Home-Away");
    }

    #[test]
    fn leaves_out_what_is_missing() {
        let path = Path::new("/p/a.jpg");
        let overrides = FactOverrides::default();
        let no_facts = PictureFacts::default();
        assert_eq!(fill_pattern("{date}_{place}_{n}", path, &no_facts, &overrides, 1, 1), "1");
        assert_eq!(fill_pattern("{place} - {name}", path, &no_facts, &overrides, 1, 1), "a");
        assert_eq!(fill_pattern("trip_{place}", path, &no_facts, &overrides, 1, 1), "trip");
        assert_eq!(fill_pattern("{place}/{name}", path, &no_facts, &overrides, 1, 1), "a");
        // Nothing at all: the old name.
        assert_eq!(fill_pattern("{place}", path, &no_facts, &overrides, 1, 1), "a");
    }

    /// Date, camera and position from EXIF (south and west below zero), and the town there.
    #[test]
    fn reads_facts() {
        use exif::{Field, In, Rational, Tag, Value};
        let temp_dir = TempDir::new("facts");
        let path = temp_dir.path().join("rio.jpg");
        let exif_field = |tag, value| Field { tag, ifd_num: In::PRIMARY, value };
        let rational = |num, denom| Rational { num, denom };
        let ascii_value = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
        crate::decode::tests::write_jpeg_with_exif(
            &path,
            &image::RgbaImage::new(4, 4),
            &[
                exif_field(Tag::Make, ascii_value("Canon")),
                exif_field(Tag::Model, ascii_value("Canon EOS R6")),
                exif_field(Tag::DateTimeOriginal, ascii_value("2024:05:01 14:03:00")),
                exif_field(Tag::GPSLatitudeRef, ascii_value("S")),
                exif_field(
                    Tag::GPSLatitude,
                    Value::Rational(vec![rational(22, 1), rational(54, 1), rational(0, 1)]),
                ),
                exif_field(Tag::GPSLongitudeRef, ascii_value("W")),
                exif_field(
                    Tag::GPSLongitude,
                    Value::Rational(vec![rational(43, 1), rational(12, 1), rational(0, 1)]),
                ),
            ],
        );
        let facts = read_facts(&path);
        assert_eq!(facts.taken_at, unix_time(2024, 5, 1, 14, 3));
        assert_eq!(facts.camera.as_deref(), Some("Canon EOS R6"));
        let (lat, lon) = facts.coordinates.unwrap();
        assert!((lat + 22.9).abs() < 0.01 && (lon + 43.2).abs() < 0.01, "{lat} {lon}");
        let place = crate::places::nearest_town(lat, lon).unwrap();
        assert_eq!((place.town.as_str(), place.country_code.as_str()), ("Rio de Janeiro", "BR"));
    }

    #[test]
    fn checks_patterns() {
        assert!(check_pattern("{date}_{n:3} {name}").is_ok());
        assert!(check_pattern("plain").is_ok());
        assert_eq!(check_pattern("{dat}"), Err("{dat}".into()));
        assert_eq!(check_pattern("{n:x}"), Err("{n:x}".into()));
        assert!(check_pattern("{date").is_err());
        assert!(check_pattern("  ").is_err());
    }

    #[test]
    fn plans_without_clashes() {
        let temp_dir = TempDir::new("names");
        let pictures: Vec<(PathBuf, PictureFacts)> = ["b.jpg", "a.png", "c"]
            .iter()
            .map(|name| (temp_dir.path().join(name), uppsala_facts()))
            .collect();
        for (path, _) in &pictures {
            std::fs::write(path, b"x").unwrap();
        }
        std::fs::write(temp_dir.path().join("trip.jpg"), b"x").unwrap();
        let overrides = FactOverrides::default();
        let planned_names = |pattern: &str| -> Vec<String> {
            plan_names(pattern, &pictures, &overrides, None, |_| None)
                .iter()
                .map(|(_, to)| to.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        // An existing file and each other: " (2)"…; the endings each keeps ("c" has none).
        assert_eq!(planned_names("trip"), ["trip (2).jpg", "trip.png", "trip"]);
        // Keeping its own name is no clash; taking another picture's is.
        assert_eq!(planned_names("{name}"), ["b.jpg", "a.png", "c"]);
        assert_eq!(planned_names("b"), ["b.jpg", "b.png", "b"]);
        assert_eq!(planned_names("a"), ["a.jpg", "a.png", "a"]);
        assert_eq!(planned_names("x.JPG"), ["x.jpg", "x.JPG.png", "x.JPG"]);
        // Into another folder, with folders from the pattern and one ending for all.
        let target_folder = temp_dir.path().join("out");
        let targets: Vec<PathBuf> =
            plan_names("{date:%Y}/x", &pictures, &overrides, Some(&target_folder), |_| Some("jpg"))
                .into_iter()
                .map(|(_, target)| target)
                .collect();
        assert_eq!(
            targets,
            [
                target_folder.join("2024/x.jpg"),
                target_folder.join("2024/x (2).jpg"),
                target_folder.join("2024/x (3).jpg")
            ]
        );
    }
}
