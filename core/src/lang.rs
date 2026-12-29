//! Every text Apertiph shows, by key, in the chosen language: `t!("viewer.next")`,
//! `t!("files.renamed", name = new)`, `tn!("count.pictures", n)`. The texts are in
//! `data/languages/<code>.toml` (English, `en.toml`, has every key; see `data/languages/README.md`).
//! The package `tiph` finds the texts and fills them in. It also has a few texts of its own.

use std::fmt::Display;

pub use tiph::lang::{code, decimal};

/// The languages Apertiph comes with: (code, file).
pub const BUILT_IN: &[(&str, &str)] = &[
    ("en", include_str!("../../data/languages/en.toml")),
    ("sv", include_str!("../../data/languages/sv.toml")),
];

/// The text for `key` (see `t!`); `n`: the number its form follows (`tn!`).
pub fn text(key: &str, n: Option<u64>, args: &[(&str, &dyn Display)]) -> String {
    // (For the tests, which have no `main`.)
    #[cfg(any(test, feature = "testing"))]
    crate::start();
    tiph::lang::text(key, n, args)
}

/// The text for a key, with `{name}`s filled in: `t!("files.renamed", name = new)`.
#[macro_export]
macro_rules! t {
    ($key:expr) => { $crate::lang::text($key, None, &[]) };
    ($key:expr, $($k:ident = $v:expr),+ $(,)?) => {
        $crate::lang::text($key, None, &[$((stringify!($k), &$v as &dyn std::fmt::Display)),+])
    };
}

/// A text with a number: its form follows the number, which fills `{count}`:
/// `tn!("count.pictures", n)`.
#[macro_export]
macro_rules! tn {
    ($key:expr, $n:expr) => { $crate::lang::text($key, Some($n as u64), &[]) };
    ($key:expr, $n:expr, $($k:ident = $v:expr),+ $(,)?) => {
        $crate::lang::text($key, Some($n as u64), &[$((stringify!($k), &$v as &dyn std::fmt::Display)),+])
    };
}
