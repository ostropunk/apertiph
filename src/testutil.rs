//! Helpers for the tests.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use adw::prelude::*;
use gtk::{gio, glib};
use image::{RgbaImage, imageops};

static COUNT: AtomicUsize = AtomicUsize::new(0);

/// A fresh folder under the system's temp folder, removed again when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("apertiph-test-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    /// One on another disk than the system's temp folder (memory, `/dev/shm`); None where there
    /// is none.
    pub fn on_another_disk(name: &str) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let shm = Path::new("/dev/shm");
        let disk = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        if disk(shm).is_none() || disk(shm) == disk(&std::env::temp_dir()) {
            eprintln!("no second disk here: skipped");
            return None;
        }
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let p = shm.join(format!("apertiph-test-{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).ok()?;
        Some(TempDir(p))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs a test where no file can be larger than `bytes`, as on a disk that is nearly full: in a process
/// of its own, as that goes for all of it. `name`: the test's, with its modules.
pub fn with_room_for(bytes: u64, name: &str, test: impl FnOnce()) {
    const IS_THERE: &str = "APERTIPH_TEST_LITTLE_SPACE";
    if std::env::var_os(IS_THERE).is_none() {
        let mut own = std::process::Command::new(std::env::current_exe().unwrap());
        let out = own.args(["--exact", name]).env(IS_THERE, "1").output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    let limit = libc::rlimit { rlim_cur: bytes, rlim_max: bytes };
    // SAFETY: plain calls, before the test does anything. A write that is too much is an error then,
    // not the end of the process.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
    }
    test();
}

/// The picture turned by `quarters` quarter turns clockwise.
pub fn turned(img: &RgbaImage, quarters: u32) -> RgbaImage {
    match quarters % 4 {
        1 => imageops::rotate90(img),
        2 => imageops::rotate180(img),
        3 => imageops::rotate270(img),
        _ => img.clone(),
    }
}

/// Runs a test that needs windows, in an application of its own. Each is a process: GTK has one thread.
/// Without a display for them (tests/grid.sh gives one) it is skipped.
pub fn in_a_window(test: impl AsyncFnOnce(&adw::Application) + 'static) {
    if std::env::var_os("APERTIPH_TEST_WINDOW").is_none() {
        eprintln!("no display for tests (tests/grid.sh has one): skipped");
        return;
    }
    gio::resources_register_include!("apertiph.gresource").unwrap();
    let app = adw::Application::builder()
        .application_id("org.example.ApertiphTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let test = Cell::new(Some(test));
    let is_done = Rc::new(Cell::new(false));
    let done = is_done.clone();
    app.connect_activate(move |app| {
        let (test, app, done) = (test.take().unwrap(), app.clone(), done.clone());
        let hold = app.hold();
        glib::spawn_future_local(async move {
            // Also when the test fails, which unwinds it.
            let _end = EndsWith(app.clone());
            test(&app).await;
            done.set(true);
            drop(hold);
        });
    });
    app.run_with_args::<&str>(&[]);
    assert!(is_done.get(), "see above");
}

struct EndsWith(adw::Application);

impl Drop for EndsWith {
    fn drop(&mut self) {
        self.0.quit();
    }
}

/// The first widget that `is_it`, `widget` or in it.
pub fn find(widget: &gtk::Widget, is_it: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if is_it(widget) {
        return Some(widget.clone());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(found) = find(&c, is_it) {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

/// More than this is a machine that needs a smaller model.
const MAX_STATES: usize = 20_000;

/// Tries every event in every state that is found, the shortest ways first, until nothing new is found:
/// what it gives is all that can be reached, each state with the first way to it. `run` starts from the
/// beginning, does these events, checks what must always hold, and gives the state.
pub fn explore<Event: Copy, State: Ord + Clone>(
    events: &[Event],
    run: impl Fn(&[Event]) -> State,
) -> BTreeMap<State, Vec<Event>> {
    let exploring = std::pin::pin!(explore_slowly(events, async |way: &[Event]| run(way)));
    match exploring.poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(ways) => ways,
        std::task::Poll::Pending => unreachable!("nothing in it waits"),
    }
}

/// The same where `run` has to wait for what it does.
pub async fn explore_slowly<Event: Copy, State: Ord + Clone>(
    events: &[Event],
    run: impl AsyncFn(&[Event]) -> State,
) -> BTreeMap<State, Vec<Event>> {
    let mut ways = BTreeMap::from([(run(&[]).await, Vec::new())]);
    let mut untried: Vec<Vec<Event>> = vec![Vec::new()];
    while !untried.is_empty() {
        for way in std::mem::take(&mut untried) {
            for event in events {
                let longer_way = [way.as_slice(), &[*event]].concat();
                if let Entry::Vacant(entry) = ways.entry(run(&longer_way).await) {
                    entry.insert(longer_way.clone());
                    untried.push(longer_way);
                }
            }
        }
        assert!(ways.len() < MAX_STATES, "more than {MAX_STATES} states");
    }
    ways
}
