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
    if let Err(e) = crate::fsx::write_atomic(&p, t.to_string().as_bytes(), None) {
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

/// Whether ratings and tags are also written to XMP sidecars next to the pictures (off unless
/// chosen: it writes into the user's folders).
pub fn sidecars() -> bool {
    read().get("xmp-sidecars").and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn set_sidecars(on: bool) {
    let mut t = read();
    t.insert("xmp-sidecars".into(), toml::Value::Boolean(on));
    write(&t);
}

fn flag(key: &str) -> bool {
    read().get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn set_flag(key: &str, on: bool) {
    let mut t = read();
    t.insert(key.into(), toml::Value::Boolean(on));
    write(&t);
}

fn text(key: &str) -> Option<String> {
    read().get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn set_text(key: &str, value: &str) {
    let mut t = read();
    t.insert(key.into(), toml::Value::String(value.into()));
    write(&t);
}

/// Whether importing moves the pictures (off: copies them).
pub fn import_move() -> bool {
    flag("import-move")
}

pub fn set_import_move(on: bool) {
    set_flag("import-move", on)
}

/// Whether place names are looked up online (Nominatim), not only in the list Snaps has.
pub fn places_online() -> bool {
    flag("places-online")
}

pub fn set_places_online(on: bool) {
    set_flag("places-online", on)
}

/// The name pattern used last for renaming, importing or exporting (`what`: "rename",
/// "import", "export").
pub fn pattern(what: &str) -> Option<String> {
    text(&format!("{what}-pattern"))
}

pub fn set_pattern(what: &str, pattern: &str) {
    set_text(&format!("{what}-pattern"), pattern)
}

/// The folder pictures were exported to last.
pub fn export_folder() -> Option<PathBuf> {
    text("export-folder").map(PathBuf::from)
}

pub fn set_export_folder(dir: &std::path::Path) {
    set_text("export-folder", &dir.to_string_lossy())
}

/// The longest side of exported pictures (0: the file as it is).
pub fn export_size() -> u32 {
    read().get("export-size").and_then(|v| v.as_integer()).and_then(|n| u32::try_from(n).ok()).unwrap_or(0)
}

pub fn set_export_size(px: u32) {
    let mut t = read();
    t.insert("export-size".into(), toml::Value::Integer(px.into()));
    write(&t);
}

/// The language chosen in settings.toml (`language = "sv"`), if any: else the system's.
pub fn language() -> Option<String> {
    read().get("language").and_then(|v| v.as_str()).map(str::to_string)
}

/// The library tab shown last (its key).
pub fn tab() -> Option<String> {
    read().get("tab").and_then(|v| v.as_str()).map(str::to_string)
}

pub fn set_tab(key: &str) {
    let mut t = read();
    t.insert("tab".into(), toml::Value::String(key.into()));
    write(&t);
}

/// How the grid is sorted.
pub fn sort() -> crate::library::Sort {
    sort_in(&read())
}

fn sort_in(t: &toml::Table) -> crate::library::Sort {
    use crate::library::{Sort, SortBy};
    let by = t.get("sort").and_then(|v| v.as_str()).and_then(SortBy::from_key);
    let reverse = t.get("sort-reverse").and_then(|v| v.as_bool()).unwrap_or(false);
    by.map_or(Sort::default(), |by| Sort { by, reverse })
}

pub fn set_sort(sort: crate::library::Sort) {
    let mut t = read();
    t.insert("sort".into(), toml::Value::String(sort.by.key().into()));
    t.insert("sort-reverse".into(), toml::Value::Boolean(sort.reverse));
    write(&t);
}

/// What "Send To…" runs: a share hub's command, which asks where the pictures go. Each word on its
/// own (no shell); `{uris}` becomes the pictures as file: URIs one a line, `{label}` a name for
/// them. Not set: the ostrobar bar's Share, when it's installed. `[]` turns Send To off.
pub fn share_command() -> Option<Vec<String>> {
    share_command_in(&read(), |p| gtk::glib::find_program_in_path(p).is_some())
}

fn share_command_in(t: &toml::Table, installed: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    match t.get("share-command") {
        Some(v) => {
            let words =
                v.as_array()?.iter().map(|w| w.as_str().map(String::from)).collect::<Option<Vec<_>>>()?;
            (!words.is_empty()).then_some(words)
        }
        None => installed("ostrobar").then(|| {
            ["ostrobar", "share", "sendFrom", "snaps", "picture", "{uris}", "{label}"]
                .map(String::from)
                .to_vec()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(s: &str) -> toml::Table {
        s.parse().unwrap()
    }

    #[test]
    fn sort() {
        use crate::library::{Sort, SortBy};
        assert_eq!(sort_in(&table("")), Sort::default());
        assert_eq!(
            sort_in(&table("sort = \"name\"\nsort-reverse = true")),
            Sort { by: SortBy::Name, reverse: true }
        );
        assert_eq!(sort_in(&table("sort = \"colour\"\nsort-reverse = true")), Sort::default());
    }

    #[test]
    fn share_command() {
        let bar = share_command_in(&table(""), |_| true).unwrap();
        assert_eq!(bar[..3], ["ostrobar", "share", "sendFrom"]);
        assert_eq!(share_command_in(&table(""), |_| false), None);
        assert_eq!(
            share_command_in(&table(r#"share-command = ["myshare", "{uris}"]"#), |_| false),
            Some(vec!["myshare".into(), "{uris}".into()])
        );
        assert_eq!(share_command_in(&table("share-command = []"), |_| true), None);
        assert_eq!(share_command_in(&table(r#"share-command = "ostrobar share""#), |_| true), None);
        assert_eq!(share_command_in(&table(r#"share-command = ["a", 1]"#), |_| true), None);
    }
}
