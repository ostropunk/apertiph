//! Files, the way Snaps handles them everywhere: a file's name as text, moving and copying
//! without ever writing over another file, and replacing a file in one step. No GTK here.

use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The file's name, as text ("" for none).
pub fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn there_already(to: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, t!("files.there_already", name = name_of(to)))
}

/// Whether something has this name: a file, a folder, or a link, even one that leads nowhere.
pub fn name_taken(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Moves `from` to `to`: renamed, or (to another disk) copied and then removed. Never over a
/// file that is there.
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        return Err(there_already(to));
    }
    fs::rename(from, to).or_else(|_| copy_new(from, to).and_then(|()| fs::remove_file(from)))
}

/// Copies `from` to `to`, with its date, permissions and extended attributes, and onto the disk.
/// Never over a file that is there; the copy has its name only once it is whole.
pub fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    if name_taken(to) {
        return Err(there_already(to));
    }
    let meta = fs::metadata(from)?;
    if !meta.is_file() {
        return Err(io::Error::other(t!("bring.not_a_file", name = from.display())));
    }
    let mut source = File::open(from)?;
    let mut part = Part::beside(to)?;
    io::copy(&mut source, &mut part.file)?;
    copy_attributes(&source, &part.file);
    // A disk without room for these (FAT) still gets the picture.
    let _ = part.file.set_permissions(meta.permissions());
    if let Ok(modified) = meta.modified() {
        let _ = part.file.set_times(fs::FileTimes::new().set_modified(modified));
    }
    part.becomes_new(to)
}

/// Writes a new file, onto the disk. Never over a file that is there; it has its name only once
/// it is whole.
pub fn write_new(to: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut part = Part::beside(to)?;
    part.file.write_all(bytes)?;
    part.becomes_new(to)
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

/// A file being written, under a hidden name in the folder it is for. Removed again unless it
/// got its real name.
struct Part {
    path: PathBuf,
    file: File,
    placed: bool,
}

impl Part {
    fn beside(to: &Path) -> io::Result<Part> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let n = COUNT.fetch_add(1, Ordering::Relaxed);
            let path = to.with_file_name(format!(".snaps-{}-{n}.part", std::process::id()));
            match File::options().read(true).write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Part { path, file, placed: false }),
                // Left by a Snaps that was stopped.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Onto the disk, then its real name, if nothing has that.
    fn becomes_new(mut self, to: &Path) -> io::Result<()> {
        self.file.sync_all()?;
        rename_new(&self.path, to)?;
        self.placed = true;
        let _ = sync_folder_of(to); // (whoever removes the original does this again, and checks)
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.placed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// A way to give the file `from` the name `to`, unless something has that. None replaces anything,
/// not even what gets the name at that very moment.
type NewName = fn(from: &Path, to: &Path) -> io::Result<()>;

/// The best first. Some file systems (network and FUSE ones) can't do the first, or neither of the
/// first two.
const NEW_NAME: [NewName; 3] = [rename_no_replace, link_then_remove, copy_then_remove];

/// Renames `from` to `to`, unless something has that name.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    first_that_works(&NEW_NAME, from, to)
}

fn first_that_works(ways: &[NewName], from: &Path, to: &Path) -> io::Result<()> {
    let mut result = Err(io::ErrorKind::Unsupported.into());
    for way in ways {
        result = way(from, to);
        match &result {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(there_already(to)),
            // EPERM: what `link` says where there are no links.
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP | libc::EPERM | libc::EMLINK)
                ) => {}
            _ => return result,
        }
    }
    result
}

fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (cf, ct) = (c(from)?, c(to)?);
    // SAFETY: two strings that end with a zero byte and live through the call.
    let done = unsafe {
        libc::renameat2(libc::AT_FDCWD, cf.as_ptr(), libc::AT_FDCWD, ct.as_ptr(), libc::RENAME_NOREPLACE)
    };
    if done == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn link_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    // (If this fails, the file is there all the same, with a hidden name too.)
    let _ = fs::remove_file(from);
    Ok(())
}

/// Written into a file that only this call can have made. Not renamed over it: another program may
/// have put its own there meanwhile. The one way in which the name is there before all of the file.
fn copy_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = File::open(from)?;
    let mut new = File::options().write(true).create_new(true).open(to)?;
    let written = (|| {
        io::copy(&mut source, &mut new)?;
        copy_attributes(&source, &new);
        let meta = source.metadata()?;
        let _ = new.set_permissions(meta.permissions());
        if let Ok(modified) = meta.modified() {
            let _ = new.set_times(fs::FileTimes::new().set_modified(modified));
        }
        new.sync_all()
    })();
    match written {
        Ok(()) => {
            let _ = fs::remove_file(from);
        }
        Err(_) if is_at(&new, to) => {
            let _ = fs::remove_file(to);
        }
        Err(_) => {}
    }
    written
}

/// Whether the open `file` is what has this name now.
fn is_at(file: &File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let same = |a: &fs::Metadata, b: &fs::Metadata| (a.dev(), a.ino()) == (b.dev(), b.ino());
    matches!((file.metadata(), path.symlink_metadata()), (Ok(a), Ok(b)) if same(&a, &b))
}

/// The names in the folder of `path`, onto the disk.
fn sync_folder_of(path: &Path) -> io::Result<()> {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    match File::open(dir)?.sync_all() {
        // A file system without this for folders.
        Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::EOPNOTSUPP | libc::ENOSYS)) => Ok(()),
        r => r,
    }
}

/// Copies the extended attributes the user and programs put on a file (`user.*`: tags, where a
/// download came from), as far as the other disk has room for them.
fn copy_attributes(from: &File, to: &File) {
    /// Asks for a size, then reads that much: what both calls below want.
    fn read(call: impl Fn(*mut libc::c_void, usize) -> isize) -> Option<Vec<u8>> {
        let size = usize::try_from(call(std::ptr::null_mut(), 0)).ok()?;
        let mut data = vec![0u8; size];
        let got = usize::try_from(call(data.as_mut_ptr().cast(), size)).ok()?;
        data.truncate(got);
        Some(data)
    }
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    // SAFETY: the files are open, and `read` gives a buffer of the size it says.
    let Some(names) = read(|p, n| unsafe { libc::flistxattr(from, p.cast(), n) }) else { return };
    for name in names.split_inclusive(|b| *b == 0).filter_map(|n| CStr::from_bytes_with_nul(n).ok()) {
        if !name.to_bytes().starts_with(b"user.") {
            continue;
        }
        // SAFETY: as above; the name ends with a zero byte, and the value is as long as it says.
        unsafe {
            if let Some(v) = read(|p, n| libc::fgetxattr(from, name.as_ptr(), p, n)) {
                libc::fsetxattr(to, name.as_ptr(), v.as_ptr().cast(), v.len(), 0);
            }
        }
    }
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

    fn unsupported(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(libc::EINVAL))
    }

    /// Many at once want the same name, on each kind of file system: one gets it, with all of its
    /// file, and the others are told.
    #[test]
    fn one_name_is_given_once() {
        let ways: [&[NewName]; 5] = [
            &NEW_NAME,
            &[unsupported, link_then_remove, copy_then_remove],
            &[unsupported, |_, _| Err(io::Error::from_raw_os_error(libc::EPERM)), copy_then_remove],
            &[link_then_remove],
            &[copy_then_remove],
        ];
        for (nr, ways) in ways.into_iter().enumerate() {
            let d = TempDir::new("fsx-one-name");
            for round in 0..40 {
                let to = d.path().join(format!("{round}.png"));
                let start = std::sync::Barrier::new(16);
                let write = |i: u8| {
                    let mut part = Part::beside(&to).unwrap();
                    part.file.write_all(&[i; 5000]).unwrap();
                    start.wait();
                    part.placed = first_that_works(ways, &part.path, &to)
                        .inspect_err(|e| assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}"))
                        .is_ok();
                    part.placed.then_some(i)
                };
                let winners: Vec<u8> = std::thread::scope(|s| {
                    let write = &write;
                    let all: Vec<_> = (0..16).map(|i| s.spawn(move || write(i))).collect();
                    all.into_iter().filter_map(|t| t.join().unwrap()).collect()
                });
                assert_eq!(winners.len(), 1, "way {nr}: {winners:?}");
                assert!(fs::read(&to).unwrap() == [winners[0]; 5000], "way {nr}");
            }
            assert_eq!(fs::read_dir(d.path()).unwrap().count(), 40, "way {nr}: no part is left");
        }
    }

    /// Nor over a link, and nothing is left if the disk fills up.
    #[test]
    fn a_copy_that_fails_leaves_the_name_free() {
        crate::testutil::with_room_for(20_000, "fsx::tests::a_copy_that_fails_leaves_the_name_free", || {
            let d = TempDir::new("fsx-fails");
            let (from, to, link) = (d.path().join("a"), d.path().join("b"), d.path().join("c"));
            let sparse = File::create(&from).unwrap();
            sparse.set_len(20_000).unwrap();
            std::os::unix::fs::symlink(&to, &link).unwrap();
            for way in NEW_NAME {
                assert_eq!(way(&from, &link).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            }
            assert!(!to.exists());
            // From now on no file may be as long as that one.
            let limit = libc::rlimit { rlim_cur: 10_000, rlim_max: 20_000 };
            // SAFETY: a plain call.
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limit) }, 0);
            assert!(copy_then_remove(&from, &to).is_err());
            assert!(name_taken(&from));
            assert!(!name_taken(&to));
        });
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
