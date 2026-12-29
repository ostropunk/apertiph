//! Counts how far each file has been turned while Apertiph runs. When many files are turned, the
//! pages are told only when all are done, seconds after the first. From these counts they see whether
//! a picture was read before or after its file was turned. Only one thread at a time turns a file, and
//! a read never gives half of the old file and half of the new.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// A file's turns since Apertiph started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Turns {
    /// How many times it was turned.
    pub count: u64,
    /// How far in all: quarter turns clockwise, 0 to 3 (four are none).
    pub quarter_turns: u32,
}

#[derive(Default)]
struct FileState {
    turns: Turns,
    is_being_turned: bool,
}

#[derive(Default)]
struct LoggedFiles {
    by_path: Mutex<HashMap<PathBuf, FileState>>,
    turn_ended: Condvar,
}

#[derive(Clone, Default)]
pub struct TurnLog(Arc<LoggedFiles>);

/// A file is being turned. Dropping this says that the turn has ended, also after a panic.
struct TurnUnderWay<'a> {
    log: &'a TurnLog,
    path: &'a Path,
}

impl Drop for TurnUnderWay<'_> {
    fn drop(&mut self) {
        if let Some(file) = self.log.lock_files().get_mut(self.path) {
            file.is_being_turned = false;
        }
        self.log.0.turn_ended.notify_all();
    }
}

impl TurnLog {
    fn lock_files(&self) -> MutexGuard<'_, HashMap<PathBuf, FileState>> {
        crate::fsx::lock_mutex(&self.0.by_path)
    }

    /// Waits until nobody turns `path`, and gives the files, locked.
    fn lock_when_not_turning(&self, path: &Path) -> MutexGuard<'_, HashMap<PathBuf, FileState>> {
        let is_being_turned = |files: &mut HashMap<PathBuf, FileState>| {
            files.get(path).is_some_and(|file| file.is_being_turned)
        };
        self.0.turn_ended.wait_while(self.lock_files(), is_being_turned).unwrap_or_else(|e| e.into_inner())
    }

    /// Turns a file with `turn_file`, clockwise by `quarter_turns`. Also gives its turns after that.
    pub fn turn_and_log<T, E>(
        &self,
        path: &Path,
        quarter_turns: u32,
        turn_file: impl FnOnce() -> Result<T, E>,
    ) -> (Result<T, E>, Turns) {
        self.lock_when_not_turning(path).entry(path.to_path_buf()).or_default().is_being_turned = true;
        let turn_under_way = TurnUnderWay { log: self, path };
        let result = turn_file();
        let mut files = self.lock_files();
        let file = files.entry(path.to_path_buf()).or_default();
        if result.is_ok() {
            file.turns = Turns {
                count: file.turns.count + 1,
                quarter_turns: (file.turns.quarter_turns + quarter_turns) % 4,
            };
        }
        let turns_after = file.turns;
        drop(files);
        drop(turn_under_way);
        (result, turns_after)
    }

    /// Reads a file with `read_file`, and again if it was turned meanwhile. Also gives the turns the
    /// file had had when it was read.
    pub fn read_between_turns<T>(&self, path: &Path, mut read_file: impl FnMut() -> T) -> (T, Turns) {
        loop {
            let turns_before =
                self.lock_when_not_turning(path).get(path).map(|file| file.turns).unwrap_or_default();
            let result = read_file();
            if self.turns_now(path) == Some(turns_before) {
                return (result, turns_before);
            }
        }
    }

    /// The file's turns now; None while it is being turned.
    pub fn turns_now(&self, path: &Path) -> Option<Turns> {
        match self.lock_files().get(path) {
            Some(file) if file.is_being_turned => None,
            state => Some(state.map(|file| file.turns).unwrap_or_default()),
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
        assert_eq!(log.turn_and_log(path, 3, || Ok::<_, ()>(())).1, Turns { count: 1, quarter_turns: 3 });
        assert_eq!(log.turn_and_log(path, 2, || Ok::<_, ()>(())).1, Turns { count: 2, quarter_turns: 1 });
        // One that failed left the file as it was.
        assert_eq!(log.turn_and_log(path, 1, || Err::<(), _>(())).1, Turns { count: 2, quarter_turns: 1 });
        assert_eq!(log.turns_now(Path::new("/b.jpg")), Some(Turns::default()));
    }

    /// A picture whose file is turned while it is read is read again, as it is then.
    #[test]
    fn what_was_read_during_a_turn_is_read_again() {
        let (log, path) = (TurnLog::default(), Path::new("/a.jpg"));
        let mut read_count = 0;
        let (result, turns) = log.read_between_turns(path, || {
            read_count += 1;
            if read_count == 1 {
                log.turn_and_log(path, 1, || Ok::<_, ()>(())).0.unwrap();
            }
            read_count
        });
        assert_eq!((result, turns), (2, Turns { count: 1, quarter_turns: 1 }));
    }

    #[test]
    fn a_read_waits_for_the_turn_to_end() {
        let (log, path) = (TurnLog::default(), Path::new("/a.jpg"));
        let (begun_sender, begun_receiver) = channel();
        let (go_on_sender, go_on_receiver) = channel::<()>();
        let thread_log = log.clone();
        let turning_thread = std::thread::spawn(move || {
            thread_log.turn_and_log(path, 1, || {
                begun_sender.send(()).unwrap();
                go_on_receiver.recv().map_err(|_| ())
            })
        });
        begun_receiver.recv().unwrap();
        assert_eq!(log.turns_now(path), None);
        let (thread_log, (read_sender, read_receiver)) = (log.clone(), channel());
        std::thread::spawn(move || {
            let mut read_count = 0;
            read_sender.send(thread_log.read_between_turns(path, || {
                read_count += 1;
                read_count
            }))
        });
        assert!(read_receiver.recv_timeout(Duration::from_millis(50)).is_err());
        go_on_sender.send(()).unwrap();
        let expected = (1, Turns { count: 1, quarter_turns: 1 });
        assert_eq!(read_receiver.recv_timeout(Duration::from_secs(5)).unwrap(), expected);
        turning_thread.join().unwrap().0.unwrap();
    }

    /// A panic while turning doesn't leave the file locked for ever.
    #[test]
    fn a_turn_that_stops_by_a_fault_has_ended() {
        let (log, path) = (TurnLog::default(), Path::new("/a.jpg"));
        let thread_log = log.clone();
        let turning_thread = std::thread::spawn(move || {
            thread_log.turn_and_log(path, 1, || -> Result<(), ()> { panic!("a fault") })
        });
        assert!(turning_thread.join().is_err());
        assert_eq!(log.turns_now(path), Some(Turns::default()));
    }
}
