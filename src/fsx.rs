//! Files, the way Snaps handles them everywhere: a file's name as text, moving and copying
//! without ever writing over another file, and replacing a file in one step. No GTK here.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

/// The file's name, as text ("" for none).
pub fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn there_already(to: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, t!("files.there_already", name = name_of(to)))
}

/// Moves `from` to `to`: renamed, or (to another disk) copied and then removed. Never over a
/// file that is there.
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        return Err(there_already(to));
    }
    fs::rename(from, to).or_else(|_| copy_new(from, to).and_then(|()| fs::remove_file(from)))
}

/// Copies `from` to `to` (its permissions too). Never over a file that is there; a copy that
/// fails halfway is taken away again.
pub fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let mut out = File::create_new(to).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => there_already(to),
        _ => e,
    })?;
    let result = (|| {
        io::copy(&mut File::open(from)?, &mut out)?;
        out.set_permissions(fs::metadata(from)?.permissions())
    })();
    if result.is_err() {
        let _ = fs::remove_file(to);
    }
    result
}

/// Replaces `path` with `bytes` in one step: a new file next to it, renamed over it, so an
/// interruption leaves the old file whole. The new file gets `mode`, else the old file's
/// permissions (a new one the usual).
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = path.with_file_name(format!(".{}.snaps-{}", name_of(path), std::process::id()));
    let result = (|| {
        let mut f = File::create(&tmp)?;
        match mode {
            Some(m) => f.set_permissions(fs::Permissions::from_mode(m))?,
            None => {
                if let Ok(old) = fs::metadata(path) {
                    f.set_permissions(old.permissions())?;
                }
            }
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn moves_and_copies_never_over_a_file() {
        let d = TempDir::new("fsx");
        let (a, b, c) = (d.path().join("a"), d.path().join("b"), d.path().join("c"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert_eq!(move_file(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(copy_new(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        copy_new(&a, &c).unwrap();
        assert_eq!(fs::read_to_string(&c).unwrap(), "a");
        fs::remove_file(&c).unwrap();
        move_file(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&c).unwrap(), "a");
    }

    #[test]
    fn write_atomic_keeps_or_sets_permissions() {
        let d = TempDir::new("fsx-write");
        let p = d.path().join("x.txt");
        fs::write(&p, "old").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&p, b"new", None).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "new");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o640);
        write_atomic(&p, b"newer", Some(0o600)).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "no temporary file left");
    }
}
