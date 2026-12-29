//! What Apertiph does without a window: the library, picture files, quick edits, settings, texts, and
//! the commands of the terminal. It has no GTK, so none of it needs a screen. The window is the
//! package `apertiph`. How the code is laid out: docs/specs.md, "The code".

#[macro_use]
pub mod lang;
pub mod cli;
pub mod colour_profile;
pub mod commands;
pub mod decode;
pub mod edits;
pub mod folder;
pub mod from_snaps;
pub mod heif;
pub mod info;
pub mod library;
pub mod names;
pub mod places;
pub mod raw;
pub mod scanner;
pub mod settings;
pub mod sidecars;
#[cfg(any(test, feature = "testing"))]
pub mod testutil;
pub mod thumbnails;
pub mod turn;
pub mod turn_log;
pub mod xmp;
pub mod zoom;

pub use tiph::fsx;

/// What the package `tiph`, which other programs use too, needs to know about Apertiph.
pub static APP: tiph::App = tiph::App {
    command: "apertiph",
    name: "Apertiph",
    old_commands: &["snaps"],
    languages: lang::BUILT_IN,
    language: settings::language,
};

/// Call this first of all, before any other thread is started: see `tiph::start`.
pub fn start() {
    tiph::start(&APP);
}

/// Whether this is built for tests, the core's own or the window's. The tests' own folders then don't count
/// as temporary.
const IS_TEST: bool = cfg!(any(test, feature = "testing"));
