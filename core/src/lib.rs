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
pub mod fsx;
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
pub mod thumbs;
pub mod turn;
pub mod turn_log;
pub mod xmp;
pub mod zoom;

/// Whether tests run this, the core's own or the window's. Texts are then English, waits are short, and the
/// tests' own folders count as lasting.
const IS_TEST: bool = cfg!(any(test, feature = "testing"));
