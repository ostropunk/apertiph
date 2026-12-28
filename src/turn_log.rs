//! How far each file has been turned while Apertiph runs. The pages hear of a turn once all the files
//! of it are done, seconds after the first of many; a picture read in between is told apart by
//! this. A file is turned by one at a time, and what is read of it is never half of each.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// A file's turns since Apertiph started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turns {
    /// How many times it was turned.
    pub count: u64,
    /// How far in all: quarter turns clockwise, 0 to 3.
    pub quarters: u32,
}

#[derive(Default)]
struct FileTurns {
    turns: Turns,
    is_being_turned: bool,
}

#[derive(Default)]
struct Files {
    by_path: Mutex<HashMap<PathBuf, FileTurns>>,
    ended: Condvar,
}

#[derive(Clone, Default)]
pub struct TurnLog(Arc<Files>);

/// A turn under way: it has ended when this goes, also if turning stopped by a fault.
struct UnderWay<'a> {
    log: &'a TurnLog,
    path: &'a Path,
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        if let Some(f) = self.log.files().get_mut(self.path) {
            f.is_being_turned = false;
        }
        self.log.0.ended.notify_all();
    }
}

impl TurnLog {
    fn files(&self) -> MutexGuard<'_, HashMap<PathBuf, FileTurns>> {
        self.0.by_path.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The files, once nobody turns `path`.
    fn when_still(&self, path: &Path) -> MutexGuard<'_, HashMap<PathBuf, FileTurns>> {
        let is_being_turned =
            |files: &mut HashMap<PathBuf, FileTurns>| files.get(path).is_some_and(|f| f.is_being_turned);
        self.0.ended.wait_while(self.files(), is_being_turned).unwrap_or_else(|e| e.into_inner())
    }

    /// Turns a file with `turn`, by `by` quarter turns clockwise. Gives its turns after that.
    pub fn turn<T, E>(
        &self,
        path: &Path,
        by: u32,
        turn: impl FnOnce() -> Result<T, E>,
    ) -> (Result<T, E>, Turns) {
        self.when_still(path).entry(path.to_path_buf()).or_default().is_being_turned = true;
        let under_way = UnderWay { log: self, path };
        let result = turn();
        let mut files = self.files();
        let file = files.entry(path.to_path_buf()).or_default();
        if result.is_ok() {
            file.turns = Turns { count: file.turns.count + 1, quarters: (file.turns.quarters + by) % 4 };
        }
        let after = file.turns;
        drop(files);
        drop(under_way);
        (result, after)
    }

    /// Reads a file with `read`, again if it was turned meanwhile. Gives the turns it was read at.
    pub fn read<T>(&self, path: &Path, mut read: impl FnMut() -> T) -> (T, Turns) {
        loop {
            let before = self.when_still(path).get(path).map(|f| f.turns).unwrap_or_default();
            let result = read();
            if self.now(path) == Some(before) {
                return (result, before);
            }
        }
    }

    /// The file's turns now; None while it is being turned.
    pub fn now(&self, path: &Path) -> Option<Turns> {
        match self.files().get(path) {
            Some(f) if f.is_being_turned => None,
            f => Some(f.map(|f| f.turns).unwrap_or_default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    #[test]
    fn counts_the_turns_that_were_made() {
        let (log, path) = (TurnLog::default(), Path::new("/a.jpg"));
        assert_eq!(log.turn(path, 3, || Ok::<_, ()>(())).1, Turns { count: 1, quarters: 3 });
        assert_eq!(log.turn(path, 2, || Ok::<_, ()>(())).1, Turns { count: 2, quarters: 1 });
        // One that failed left the file as it was.
        assert_eq!(log.turn(path, 1, || Err::<(), _>(())).1, Turns { count: 2, quarters: 1 });
        assert_eq!(log.now(Path::new("/b.jpg")), Some(Turns::default()));
    }

    /// A picture whose file is turned while it is read is read again, as it is then.
    #[test]
    fn what_was_read_during_a_turn_is_read_again() {
        let (log, path) = (TurnLog::default(), Path::new("/a.jpg"));
        let mut reads = 0;
        let (read, turns) = log.read(path, || {
            reads += 1;
            if reads == 1 {
                log.turn(path, 1, || Ok::<_, ()>(())).0.unwrap();
            }
            reads
        });
        assert_eq!((read, turns), (2, Turns { count: 1, quarters: 1 }));
    }

    #[test]
    fn a_read_waits_for_the_turn_to_end() {
        let (log, path) = (TurnLog::default(), Path::new("/a.jpg"));
        let (begun, has_begun) = channel();
        let (go_on, may_go_on) = channel::<()>();
        let l = log.clone();
        let turning = std::thread::spawn(move || {
            l.turn(path, 1, || {
                begun.send(()).unwrap();
                may_go_on.recv().map_err(|_| ())
            })
        });
        has_begun.recv().unwrap();
        assert_eq!(log.now(path), None);
        let (l, (tell, told)) = (log.clone(), channel());
        std::thread::spawn(move || {
            let mut reads = 0;
            tell.send(l.read(path, || {
                reads += 1;
                reads
            }))
        });
        assert!(told.recv_timeout(Duration::from_millis(50)).is_err());
        go_on.send(()).unwrap();
        let once_after = (1, Turns { count: 1, quarters: 1 });
        assert_eq!(told.recv_timeout(Duration::from_secs(5)).unwrap(), once_after);
        turning.join().unwrap().0.unwrap();
    }

    /// A fault while turning doesn't leave the file closed for ever.
    #[test]
    fn a_turn_that_stops_by_a_fault_has_ended() {
        let (log, path) = (TurnLog::default(), Path::new("/a.jpg"));
        let l = log.clone();
        let turning = std::thread::spawn(move || l.turn(path, 1, || -> Result<(), ()> { panic!("a fault") }));
        assert!(turning.join().is_err());
        assert_eq!(log.now(path), Some(Turns::default()));
    }
}
