//! Which pictures a folder holds, and in which order.

use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};

use crate::fsx::name_of;

/// File name endings Apertiph lists in a folder. A file opened by name is shown whatever its name.
pub const PICTURE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "webp", "gif", "bmp", "tif", "tiff", "ico", "tga", "qoi",
    "ppm", "pgm", "pbm", "pam", "pnm", "heic", "heif", "hif", "avif",
];

/// Whether the file is a picture: by its name's ending, or else by its first bytes. (A download's name
/// can lack the ending.)
pub fn is_picture(path: &Path) -> bool {
    path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| {
        PICTURE_EXTENSIONS.iter().any(|known_extension| known_extension.eq_ignore_ascii_case(extension))
    }) || crate::raw::is_raw(path)
        || format_by_content(path).is_some()
        || crate::heif::format_name(path).is_some()
}

/// A picture's path with the ending that its contents call for, if its name lacks a picture's ending:
/// a download's `tree.org&utm_content=original` becomes `tree.jpg`. None: the name has a picture's
/// ending already, or the file isn't a picture. What stands after the last dot is replaced if it can't
/// be an ending (too long, or with signs in it: `org&utm_…`); otherwise it stays (`photo.v2.jpg`).
pub fn repaired_path(path: &Path) -> Option<PathBuf> {
    let extension = path.extension().and_then(|extension| extension.to_str());
    if extension.is_some_and(|extension| {
        PICTURE_EXTENSIONS.iter().any(|known_extension| known_extension.eq_ignore_ascii_case(extension))
    }) || crate::raw::is_raw(path)
    {
        return None;
    }
    let new_extension = match format_by_content(path) {
        Some(format) => crate::decode::extension_of(format)?,
        None => match crate::heif::format_name(path)? {
            "AVIF" => "avif",
            _ => "heic",
        },
    };
    let name = path.file_name()?.to_str()?;
    let has_junk_extension = extension.is_some_and(|extension| {
        extension.len() > 5 || !extension.chars().all(|character| character.is_ascii_alphanumeric())
    });
    let stem = if has_junk_extension { path.file_stem()?.to_str()? } else { name };
    Some(path.with_file_name(format!("{stem}.{new_extension}")))
}

/// The format that a file's first bytes say, if the image crate reads it and Apertiph shows it. (For HEIC
/// and AVIF, see `heif::format_name`.)
pub fn format_by_content(path: &Path) -> Option<image::ImageFormat> {
    let format = image::guess_format(&crate::fsx::first_bytes::<32>(path)?).ok()?;
    crate::decode::can_read_format(format).then_some(format)
}

fn is_hidden(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with('.'))
}

/// The pictures directly in `folder` (not in sub-folders), without hidden files, in natural name order.
pub fn pictures_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| !is_hidden(path) && path.is_file() && is_picture(path))
        .collect();
    sort_naturally(&mut files, |path| name_of(path));
    Ok(files)
}

/// Sorts `items` by their names (`name`), the way people count. Each name is made once, not
/// at every comparison.
pub fn sort_naturally<T>(items: &mut Vec<T>, name: impl Fn(&T) -> String) {
    let mut named: Vec<(String, T)> = items.drain(..).map(|item| (name(&item), item)).collect();
    named.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    items.extend(named.into_iter().map(|(_, item)| item));
}

/// Compares names the way people count: "img2" before "img10", case ignored.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut rest_a, mut rest_b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (rest_a.peek().copied(), rest_b.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(char_a), Some(char_b)) if char_a.is_ascii_digit() && char_b.is_ascii_digit() => {
                let take_digits = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(digit) = chars.peek().copied().filter(char::is_ascii_digit) {
                        digits.push(digit);
                        chars.next();
                    }
                    digits
                };
                let (digits_a, digits_b) = (take_digits(&mut rest_a), take_digits(&mut rest_b));
                let (digits_a, digits_b) =
                    (digits_a.trim_start_matches('0'), digits_b.trim_start_matches('0'));
                match digits_a.len().cmp(&digits_b.len()).then_with(|| digits_a.cmp(digits_b)) {
                    Ordering::Equal => {}
                    order => return order,
                }
            }
            (Some(char_a), Some(char_b)) => {
                match char_a.to_lowercase().cmp(char_b.to_lowercase()) {
                    Ordering::Equal => {}
                    order => return order,
                }
                rest_a.next();
                rest_b.next();
            }
        }
    }
}

/// What to show after opening some paths: the pictures to step through, and the one to start at.
#[derive(Debug, PartialEq)]
pub struct OpenedPictures {
    pub pictures: Vec<PathBuf>,
    pub start_index: usize,
}

/// One folder: its pictures from the first. One file: its folder's pictures, starting at it.
/// Several paths: those files (and the pictures of any folders among them), in the order given.
pub fn open_paths(paths: &[PathBuf]) -> io::Result<OpenedPictures> {
    match paths {
        [] => Ok(OpenedPictures { pictures: vec![], start_index: 0 }),
        [folder] if folder.is_dir() => Ok(OpenedPictures { pictures: pictures_in(folder)?, start_index: 0 }),
        [path] => {
            if !path.is_file() {
                return Err(io::Error::new(io::ErrorKind::NotFound, t!("folder.no_such_file")));
            }
            let parent =
                path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let mut pictures = pictures_in(parent).unwrap_or_default();
            let start_index =
                match pictures.iter().position(|picture| picture.file_name() == path.file_name()) {
                    Some(i) => i,
                    None => {
                        // Not listed (an unknown ending, or hidden): show it anyway, in name order.
                        let name = name_of(path);
                        let index = pictures.partition_point(|picture| {
                            natural_cmp(&name_of(picture), &name) == Ordering::Less
                        });
                        pictures.insert(index, parent.join(path.file_name().unwrap_or_default()));
                        index
                    }
                };
            Ok(OpenedPictures { pictures, start_index })
        }
        paths => {
            let mut pictures = vec![];
            for path in paths {
                if path.is_dir() {
                    pictures.extend(pictures_in(path)?);
                } else if path.is_file() {
                    pictures.push(path.clone());
                }
            }
            Ok(OpenedPictures { pictures, start_index: 0 })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn natural_order() {
        let mut names = vec!["img10.jpg", "IMG2.jpg", "img1.jpg", "a.png", "img02.jpg", "B.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        // Names equal but for case or leading zeros keep a fixed order (plain byte order).
        assert_eq!(names, ["a.png", "B.png", "img1.jpg", "IMG2.jpg", "img02.jpg", "img10.jpg"]);
    }

    #[test]
    fn lists_pictures_only() {
        let temp_dir = TempDir::new("list");
        for name in ["b10.JPG", "b9.png", ".hidden.png", "notes.txt", "c.webp"] {
            std::fs::write(temp_dir.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(temp_dir.path().join("sub.png")).unwrap();
        let names: Vec<String> =
            pictures_in(temp_dir.path()).unwrap().iter().map(|path| name_of(path)).collect();
        assert_eq!(names, ["b9.png", "b10.JPG", "c.webp"]);
    }

    /// A picture whose name lost its ending (a download's `…&utm_content=original`) is found by
    /// its first bytes; other files without one aren't.
    #[test]
    fn finds_pictures_by_content() {
        let temp_dir = TempDir::new("by-content");
        let mut jpeg = vec![];
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(temp_dir.path().join("tree.org&utm_content=original"), &jpeg).unwrap();
        std::fs::write(temp_dir.path().join("README"), b"just words").unwrap();
        std::fs::write(temp_dir.path().join("clip.mp4"), b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom").unwrap();
        let names: Vec<String> =
            pictures_in(temp_dir.path()).unwrap().iter().map(|path| name_of(path)).collect();
        assert_eq!(names, ["tree.org&utm_content=original"]);
        let picture = temp_dir.path().join("tree.org&utm_content=original");
        assert_eq!(crate::decode::format_name_of_file(&picture), Some("JPEG"));
        assert!(crate::turn::can_turn(&picture));
        assert_eq!(repaired_path(&picture), Some(temp_dir.path().join("tree.jpg")));
        for (name, expected_name) in [("photo", "photo.jpg"), ("photo.v2", "photo.v2.jpg")] {
            std::fs::write(temp_dir.path().join(name), &jpeg).unwrap();
            assert_eq!(repaired_path(&temp_dir.path().join(name)), Some(temp_dir.path().join(expected_name)));
        }
        std::fs::write(temp_dir.path().join("fine.JPG"), &jpeg).unwrap();
        assert_eq!(repaired_path(&temp_dir.path().join("fine.JPG")), None);
        assert_eq!(repaired_path(&temp_dir.path().join("README")), None);
    }

    /// A pipe isn't a picture, and Apertiph never waits for something to be written to it.
    #[test]
    fn a_pipe_in_the_folder_holds_nothing_up() {
        let temp_dir = TempDir::new("pipe");
        std::fs::write(temp_dir.path().join("a.png"), b"x").unwrap();
        for name in ["pipe", ".hidden", "pipe.png"] {
            let mkfifo_status =
                std::process::Command::new("mkfifo").arg(temp_dir.path().join(name)).status().unwrap();
            assert!(mkfifo_status.success());
        }
        let (result_sender, result_receiver) = std::sync::mpsc::channel();
        let folder = temp_dir.path().to_path_buf();
        std::thread::spawn(move || {
            let listed_pictures = pictures_in(&folder).unwrap();
            let pipe = folder.join("pipe");
            let pipe_answers = (is_picture(&pipe), crate::heif::format_name(&pipe), repaired_path(&pipe));
            let mut conn = crate::library::open(&folder.join("library/library.db")).unwrap();
            crate::library::add_root(&conn, &folder).unwrap();
            let added_count = crate::library::scan(&mut conn, true).unwrap().added;
            result_sender.send((listed_pictures, pipe_answers, added_count)).unwrap();
        });
        let (listed_pictures, pipe_answers, added_count) =
            result_receiver.recv_timeout(std::time::Duration::from_secs(20)).expect("held up");
        assert_eq!(listed_pictures, [temp_dir.path().join("a.png")]);
        assert_eq!((pipe_answers, added_count), ((false, None, None), 1));
    }

    #[test]
    fn open_file_starts_at_it() {
        let temp_dir = TempDir::new("open");
        for name in ["1.png", "2.png", "3.png", "odd.raw"] {
            std::fs::write(temp_dir.path().join(name), b"x").unwrap();
        }
        let opened = open_paths(&[temp_dir.path().join("2.png")]).unwrap();
        assert_eq!(opened.start_index, 1);
        assert_eq!(opened.pictures.len(), 3);
        // A file with an ending Apertiph doesn't list is still shown, in name order.
        let opened = open_paths(&[temp_dir.path().join("odd.raw")]).unwrap();
        assert_eq!(opened.pictures.len(), 4);
        assert_eq!(name_of(&opened.pictures[opened.start_index]), "odd.raw");
        assert_eq!(opened.start_index, 3);
    }

    #[test]
    fn open_folder_and_several() {
        let temp_dir = TempDir::new("several");
        for name in ["a.png", "b.png"] {
            std::fs::write(temp_dir.path().join(name), b"x").unwrap();
        }
        assert_eq!(open_paths(&[temp_dir.path().to_path_buf()]).unwrap().pictures.len(), 2);
        let opened = open_paths(&[temp_dir.path().join("b.png"), temp_dir.path().join("a.png")]).unwrap();
        assert_eq!(opened.pictures, [temp_dir.path().join("b.png"), temp_dir.path().join("a.png")]);
        assert!(open_paths(&[temp_dir.path().join("missing.png")]).is_err());
        assert_eq!(open_paths(&[]).unwrap().pictures.len(), 0);
    }
}
