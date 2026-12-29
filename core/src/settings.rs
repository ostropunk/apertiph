//! Settings Apertiph keeps between runs: `~/.config/apertiph/settings.toml`. Only what the user chose;
//! anything missing or unreadable is the default.

use std::path::{Path, PathBuf};

pub const DEFAULT_SLIDESHOW_SECS: u32 = 5;
/// The slideshow intervals the menu offers, in seconds.
pub const SLIDESHOW_INTERVALS_SECS: &[u32] = &[3, 5, 10, 30];

pub fn path() -> PathBuf {
    glib::user_config_dir().join("apertiph").join("settings.toml")
}

fn read() -> toml::Table {
    tiph::settings::read(&path()).unwrap_or_default()
}

/// Saves a setting with the others in the file.
fn change(edit: impl FnOnce(&mut toml::Table)) {
    if let Err(e) = tiph::settings::change(&path(), edit) {
        glib::g_warning!("apertiph", "couldn't save {}: {e}", path().display());
    }
}

/// Seconds per picture in a slideshow.
pub fn slideshow_interval() -> u32 {
    read()
        .get("slideshow-interval")
        .and_then(|value| value.as_integer())
        .and_then(|secs| u32::try_from(secs).ok())
        .filter(|secs| (1..=3600).contains(secs))
        .unwrap_or(DEFAULT_SLIDESHOW_SECS)
}

pub fn set_slideshow_interval(secs: u32) {
    change(|table| {
        table.insert("slideshow-interval".into(), toml::Value::Integer(secs.into()));
    });
}

/// Whether ratings and tags are also written to XMP sidecars next to the pictures (off unless
/// chosen: it writes into the user's folders).
pub fn writes_sidecars() -> bool {
    read().get("xmp-sidecars").and_then(|value| value.as_bool()).unwrap_or(false)
}

pub fn set_writes_sidecars(on: bool) {
    change(|table| {
        table.insert("xmp-sidecars".into(), toml::Value::Boolean(on));
    });
}

fn bool_setting(key: &str) -> bool {
    read().get(key).and_then(|value| value.as_bool()).unwrap_or(false)
}

fn set_bool_setting(key: &str, on: bool) {
    change(|table| {
        table.insert(key.into(), toml::Value::Boolean(on));
    });
}

fn text_setting(key: &str) -> Option<String> {
    read().get(key).and_then(|value| value.as_str()).map(str::to_string)
}

fn set_text_setting(key: &str, value: &str) {
    change(|table| {
        table.insert(key.into(), toml::Value::String(value.into()));
    });
}

/// Whether importing moves the pictures (off: copies them).
pub fn import_moves_files() -> bool {
    bool_setting("import-move")
}

pub fn set_import_moves_files(on: bool) {
    set_bool_setting("import-move", on)
}

/// Whether place names are looked up online too (Nominatim), not only in the list that comes with Apertiph.
pub fn looks_up_places_online() -> bool {
    bool_setting("places-online")
}

pub fn set_looks_up_places_online(on: bool) {
    set_bool_setting("places-online", on)
}

/// The name pattern used last for an `action`: "rename", "import" or "export".
pub fn name_pattern(action: &str) -> Option<String> {
    text_setting(&format!("{action}-pattern"))
}

pub fn set_name_pattern(action: &str, pattern: &str) {
    set_text_setting(&format!("{action}-pattern"), pattern)
}

/// The folder pictures were exported to last.
pub fn export_folder() -> Option<PathBuf> {
    text_setting("export-folder").map(PathBuf::from)
}

pub fn set_export_folder(folder: &Path) {
    set_text_setting("export-folder", &folder.to_string_lossy())
}

/// The longest side of exported pictures, in pixels (0: the file is exported as it is).
pub fn export_longest_side() -> u32 {
    read()
        .get("export-size")
        .and_then(|value| value.as_integer())
        .and_then(|pixels| u32::try_from(pixels).ok())
        .unwrap_or(0)
}

pub fn set_export_longest_side(pixels: u32) {
    change(|table| {
        table.insert("export-size".into(), toml::Value::Integer(pixels.into()));
    });
}

/// The language chosen in settings.toml (`language = "sv"`). None: the system's is used.
pub fn language() -> Option<String> {
    read().get("language").and_then(|value| value.as_str()).map(str::to_string)
}

/// The library tab shown last (its key).
pub fn last_tab() -> Option<String> {
    read().get("tab").and_then(|value| value.as_str()).map(str::to_string)
}

pub fn set_last_tab(key: &str) {
    change(|table| {
        table.insert("tab".into(), toml::Value::String(key.into()));
    });
}

/// How the grid is sorted.
pub fn sort() -> crate::library::Sort {
    sort_in(&read())
}

fn sort_in(table: &toml::Table) -> crate::library::Sort {
    use crate::library::{Sort, SortBy};
    let by = table.get("sort").and_then(|value| value.as_str()).and_then(SortBy::from_key);
    let is_reversed = table.get("sort-reverse").and_then(|value| value.as_bool()).unwrap_or(false);
    by.map_or(Sort::default(), |by| Sort { by, is_reversed })
}

pub fn set_sort(sort: crate::library::Sort) {
    change(|table| {
        table.insert("sort".into(), toml::Value::String(sort.by.key().into()));
        table.insert("sort-reverse".into(), toml::Value::Boolean(sort.is_reversed));
    });
}

/// The command that "Send To…" runs: a program that asks where the pictures are to go. It is a list of
/// words, run without a shell. `{uris}` becomes the pictures as `file:` URIs, one on each line; `{paths}`
/// their full paths; `{label}` a name for them. If it isn't set, it is the ostrobar bar's Share, when
/// ostrobar is installed. `[]` turns Send To off.
pub fn share_command() -> Option<Vec<String>> {
    share_command_in(&read(), |program| glib::find_program_in_path(program).is_some())
}

fn share_command_in(table: &toml::Table, is_installed: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    match table.get("share-command") {
        Some(value) => {
            let words = value
                .as_array()?
                .iter()
                .map(|word| word.as_str().map(String::from))
                .collect::<Option<Vec<_>>>()?;
            (!words.is_empty()).then_some(words)
        }
        None => is_installed("ostrobar").then(|| {
            ["ostrobar", "share", "send", "picture", "{paths}", "{label}"].map(String::from).to_vec()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn sort() {
        use crate::library::{Sort, SortBy};
        assert_eq!(sort_in(&table("")), Sort::default());
        assert_eq!(
            sort_in(&table("sort = \"name\"\nsort-reverse = true")),
            Sort { by: SortBy::Name, is_reversed: true }
        );
        assert_eq!(sort_in(&table("sort = \"colour\"\nsort-reverse = true")), Sort::default());
    }

    #[test]
    fn share_command() {
        let default_command = share_command_in(&table(""), |_| true).unwrap();
        assert_eq!(default_command[..5], ["ostrobar", "share", "send", "picture", "{paths}"]);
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
