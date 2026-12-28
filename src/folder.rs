//! Which pictures a folder holds, and in which order.

use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};

use crate::fsx::name_of;

/// File name endings Apertiph lists in a folder. A file opened by name is shown whatever its name.
pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "webp", "gif", "bmp", "tif", "tiff", "ico", "tga", "qoi",
    "ppm", "pgm", "pbm", "pam", "pnm", "heic", "heif", "hif", "avif",
];

/// A picture by its name, else (a name without a picture's ending, as a download's can be) by
/// its first bytes.
pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
        || crate::raw::is_raw(path)
        || format_by_content(path).is_some()
        || crate::heif::kind(path).is_some()
}

/// The name a picture should have when its own lacks the ending its contents call for (a
/// download's `tree.org&utm_content=original`, or no ending at all): `tree.jpg`. None: its
/// ending is a picture's already, or it isn't a picture. An ending that is no ending (too long,
/// or holding signs: `org&utm_…`) is replaced; a short one (`photo.v2`) is kept before the new.
pub fn repaired_name(path: &Path) -> Option<PathBuf> {
    let ext = path.extension().and_then(|e| e.to_str());
    if ext.is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e))) || crate::raw::is_raw(path) {
        return None;
    }
    let ending = match format_by_content(path) {
        Some(f) => crate::decode::ending(f)?,
        None => match crate::heif::kind(path)? {
            "AVIF" => "avif",
            _ => "heic",
        },
    };
    let name = path.file_name()?.to_str()?;
    let junk = ext.is_some_and(|e| e.len() > 5 || !e.chars().all(|c| c.is_ascii_alphanumeric()));
    let stem = if junk { path.file_stem()?.to_str()? } else { name };
    Some(path.with_file_name(format!("{stem}.{ending}")))
}

/// The format a file's first bytes say, if it is one Apertiph reads (by the image crate: HEIC and
/// AVIF are `heif::kind`).
pub fn format_by_content(path: &Path) -> Option<image::ImageFormat> {
    let f = image::guess_format(&crate::fsx::first_bytes::<32>(path)?).ok()?;
    crate::decode::reads(f).then_some(f)
}

fn is_hidden(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))
}

/// The pictures directly in `dir` (not in sub-folders), hidden files left out, in natural
/// name order.
pub fn pictures_in(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| !is_hidden(p) && p.is_file() && is_picture(p))
        .collect();
    sort_naturally(&mut files, |p| name_of(p));
    Ok(files)
}

/// Sorts `items` by their names (`name`), the way people count. Each name is made once, not
/// at every comparison.
pub fn sort_naturally<T>(items: &mut Vec<T>, name: impl Fn(&T) -> String) {
    let mut named: Vec<(String, T)> = items.drain(..).map(|t| (name(&t), t)).collect();
    named.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    items.extend(named.into_iter().map(|(_, t)| t));
}

/// Compares names the way people count: "img2" before "img10", case ignored.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (n, m) = (take(&mut x), take(&mut y));
                let (n, m) = (n.trim_start_matches('0'), m.trim_start_matches('0'));
                match n.len().cmp(&m.len()).then_with(|| n.cmp(m)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(c), Some(d)) => {
                match c.to_lowercase().cmp(d.to_lowercase()) {
                    Ordering::Equal => {}
                    other => return other,
                }
                x.next();
                y.next();
            }
        }
    }
}

/// What to show after opening some paths: the list to step through and where to start.
#[derive(Debug, PartialEq)]
pub struct Opened {
    pub files: Vec<PathBuf>,
    pub index: usize,
}

/// One folder: its pictures from the first. One file: its folder's pictures, starting at it.
/// Several paths: those files (and the pictures of any folders among them), in the order given.
pub fn open(paths: &[PathBuf]) -> io::Result<Opened> {
    match paths {
        [] => Ok(Opened { files: vec![], index: 0 }),
        [one] if one.is_dir() => Ok(Opened { files: pictures_in(one)?, index: 0 }),
        [one] => {
            if !one.is_file() {
                return Err(io::Error::new(io::ErrorKind::NotFound, t!("folder.no_such_file")));
            }
            let parent = one.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let mut files = pictures_in(parent).unwrap_or_default();
            let index = match files.iter().position(|f| f.file_name() == one.file_name()) {
                Some(i) => i,
                None => {
                    // Not listed (an unknown ending, or hidden): show it anyway, in name order.
                    let name = name_of(one);
                    let i = files.partition_point(|f| natural_cmp(&name_of(f), &name) == Ordering::Less);
                    files.insert(i, parent.join(one.file_name().unwrap_or_default()));
                    i
                }
            };
            Ok(Opened { files, index })
        }
        many => {
            let mut files = vec![];
            for p in many {
                if p.is_dir() {
                    files.extend(pictures_in(p)?);
                } else if p.is_file() {
                    files.push(p.clone());
                }
            }
            Ok(Opened { files, index: 0 })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn natural_order() {
        let mut v = vec!["img10.jpg", "IMG2.jpg", "img1.jpg", "a.png", "img02.jpg", "B.png"];
        v.sort_by(|a, b| natural_cmp(a, b));
        // Names equal but for case or leading zeros keep a fixed order (plain byte order).
        assert_eq!(v, ["a.png", "B.png", "img1.jpg", "IMG2.jpg", "img02.jpg", "img10.jpg"]);
    }

    #[test]
    fn lists_pictures_only() {
        let d = TempDir::new("list");
        for n in ["b10.JPG", "b9.png", ".hidden.png", "notes.txt", "c.webp"] {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        std::fs::create_dir(d.path().join("sub.png")).unwrap();
        let names: Vec<String> = pictures_in(d.path()).unwrap().iter().map(|p| name_of(p)).collect();
        assert_eq!(names, ["b9.png", "b10.JPG", "c.webp"]);
    }

    /// A picture whose name lost its ending (a download's `…&utm_content=original`) is found by
    /// its first bytes; other files without one aren't.
    #[test]
    fn finds_pictures_by_content() {
        let d = TempDir::new("by-content");
        let mut jpeg = vec![];
        image::RgbImage::new(4, 4)
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(d.path().join("tree.org&utm_content=original"), &jpeg).unwrap();
        std::fs::write(d.path().join("README"), b"just words").unwrap();
        std::fs::write(d.path().join("clip.mp4"), b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom").unwrap();
        let names: Vec<String> = pictures_in(d.path()).unwrap().iter().map(|p| name_of(p)).collect();
        assert_eq!(names, ["tree.org&utm_content=original"]);
        let p = d.path().join("tree.org&utm_content=original");
        assert_eq!(crate::decode::name_by_path(&p), Some("JPEG"));
        assert!(crate::turn::can_turn(&p));
        assert_eq!(repaired_name(&p), Some(d.path().join("tree.jpg")));
        for (name, want) in [("photo", "photo.jpg"), ("photo.v2", "photo.v2.jpg")] {
            std::fs::write(d.path().join(name), &jpeg).unwrap();
            assert_eq!(repaired_name(&d.path().join(name)), Some(d.path().join(want)));
        }
        std::fs::write(d.path().join("fine.JPG"), &jpeg).unwrap();
        assert_eq!(repaired_name(&d.path().join("fine.JPG")), None);
        assert_eq!(repaired_name(&d.path().join("README")), None);
    }

    /// A pipe is no picture, and nothing waits for what may never be written to it.
    #[test]
    fn a_pipe_in_the_folder_holds_nothing_up() {
        let d = TempDir::new("pipe");
        std::fs::write(d.path().join("a.png"), b"x").unwrap();
        for name in ["pipe", ".hidden", "pipe.png"] {
            let made = std::process::Command::new("mkfifo").arg(d.path().join(name)).status().unwrap();
            assert!(made.success());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = d.path().to_path_buf();
        std::thread::spawn(move || {
            let listed = pictures_in(&dir).unwrap();
            let pipe = dir.join("pipe");
            let kinds = (is_picture(&pipe), crate::heif::kind(&pipe), repaired_name(&pipe));
            let mut conn = crate::library::open(&dir.join("library/library.db")).unwrap();
            crate::library::add_root(&conn, &dir).unwrap();
            let added = crate::library::scan(&mut conn, true).unwrap().added;
            tx.send((listed, kinds, added)).unwrap();
        });
        let (listed, kinds, added) = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("held up");
        assert_eq!(listed, [d.path().join("a.png")]);
        assert_eq!((kinds, added), ((false, None, None), 1));
    }

    #[test]
    fn open_file_starts_at_it() {
        let d = TempDir::new("open");
        for n in ["1.png", "2.png", "3.png", "odd.raw"] {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        let o = open(&[d.path().join("2.png")]).unwrap();
        assert_eq!(o.index, 1);
        assert_eq!(o.files.len(), 3);
        // A file with an ending Apertiph doesn't list is still shown, in name order.
        let o = open(&[d.path().join("odd.raw")]).unwrap();
        assert_eq!(o.files.len(), 4);
        assert_eq!(name_of(&o.files[o.index]), "odd.raw");
        assert_eq!(o.index, 3);
    }

    #[test]
    fn open_folder_and_several() {
        let d = TempDir::new("several");
        for n in ["a.png", "b.png"] {
            std::fs::write(d.path().join(n), b"x").unwrap();
        }
        assert_eq!(open(&[d.path().to_path_buf()]).unwrap().files.len(), 2);
        let o = open(&[d.path().join("b.png"), d.path().join("a.png")]).unwrap();
        assert_eq!(o.files, [d.path().join("b.png"), d.path().join("a.png")]);
        assert!(open(&[d.path().join("missing.png")]).is_err());
        assert_eq!(open(&[]).unwrap().files.len(), 0);
    }
}
