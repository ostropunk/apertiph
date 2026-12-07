//! Settings Snaps keeps between runs: `~/.config/snaps/settings.toml`. Only what the user chose;
//! anything missing or unreadable is the default.

use std::path::PathBuf;

pub const DEFAULT_INTERVAL: u32 = 5;
/// The slideshow intervals the menu offers, in seconds.
pub const INTERVALS: &[u32] = &[3, 5, 10, 30];

pub fn path() -> PathBuf {
    gtk::glib::user_config_dir().join("snaps").join("settings.toml")
}

fn read() -> toml::Table {
    std::fs::read_to_string(path()).ok().and_then(|s| s.parse::<toml::Table>().ok()).unwrap_or_default()
}

fn write(t: &toml::Table) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&p, t.to_string()) {
        gtk::glib::g_warning!("snaps", "couldn't save {}: {e}", p.display());
    }
}

/// Seconds per picture in a slideshow.
pub fn slideshow_interval() -> u32 {
    read()
        .get("slideshow-interval")
        .and_then(|v| v.as_integer())
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| (1..=3600).contains(n))
        .unwrap_or(DEFAULT_INTERVAL)
}

pub fn set_slideshow_interval(secs: u32) {
    let mut t = read();
    t.insert("slideshow-interval".into(), toml::Value::Integer(secs.into()));
    write(&t);
}
