//! docs/database.md says what the library file has: every table, column and index of a new library, and
//! nothing else. Its examples run, and give what they say.

use std::collections::BTreeSet;

use super::*;
use crate::testutil::TempDir;

const PAGE: &str = include_str!("../../../docs/database.md");

/// The rows of the first Markdown table in `text`: the first cell without its backticks, and the second cell.
fn table_rows(text: &str) -> Vec<(String, String)> {
    let table =
        text.lines().skip_while(|line| !line.starts_with('|')).take_while(|line| line.starts_with('|'));
    table
        .skip(2)
        .map(|row| {
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            (cells[1].trim_matches('`').to_string(), cells[2].to_string())
        })
        .collect()
}

/// The part of the page under a heading, up to the next `##` heading.
fn section<'a>(page: &'a str, heading: &str) -> &'a str {
    let start = page.find(&format!("\n{heading}\n")).unwrap_or_else(|| panic!("no “{heading}”"));
    let text = &page[start + heading.len() + 2..];
    &text[..text.find("\n## ").unwrap_or(text.len())]
}

/// "table.column TYPE" for each column, and "index NAME" for each index.
fn names_on_page(page: &str) -> Vec<String> {
    let mut names = vec![];
    for part in section(page, "## The tables").split("\n### ").skip(1) {
        let table = part.lines().next().unwrap().trim_matches('`');
        names.extend(
            table_rows(part)
                .into_iter()
                .map(|(column, column_type)| format!("{table}.{column} {column_type}")),
        );
    }
    names.extend(
        table_rows(section(page, "## Indexes")).into_iter().map(|(index, _)| format!("index {index}")),
    );
    names
}

fn names_in_library(conn: &Connection) -> BTreeSet<String> {
    let read_texts = |sql: &str| -> Vec<String> {
        let mut statement = conn.prepare(sql).unwrap();
        statement.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    let mut names = read_texts(
        "SELECT t.name || '.' || c.name || ' ' || c.type FROM sqlite_schema t, pragma_table_info(t.name) c
         WHERE t.type = 'table' AND t.name NOT LIKE 'sqlite_%'",
    );
    // (SQLite's own, for keys, have no SQL.)
    names.extend(read_texts(
        "SELECT 'index ' || name FROM sqlite_schema WHERE type = 'index' AND sql IS NOT NULL",
    ));
    names.into_iter().collect()
}

/// What the page and the library don't agree on.
fn differences(page: &str, conn: &Connection) -> Vec<String> {
    let (page_names, library_names) = (names_on_page(page), names_in_library(conn));
    let unique_page_names: BTreeSet<String> = page_names.iter().cloned().collect();
    let mut problems: Vec<String> =
        library_names.difference(&unique_page_names).map(|name| format!("not on the page: {name}")).collect();
    problems.extend(
        unique_page_names.difference(&library_names).map(|name| format!("not in the library: {name}")),
    );
    if page_names.len() != unique_page_names.len() {
        problems.push("named twice".into());
    }
    // In the text too: `table.column`.
    let columns: BTreeSet<&str> = library_names.iter().filter_map(|name| name.split(' ').next()).collect();
    let is_table = |name: &str| columns.iter().any(|column| column.split('.').next() == Some(name));
    for word in page.split('`').skip(1).step_by(2) {
        if word.split_once('.').is_some_and(|(table, _)| is_table(table)) && !columns.contains(word) {
            problems.push(format!("not in the library: {word}"));
        }
    }
    problems
}

#[test]
fn the_page_names_what_the_library_has() {
    let temp_dir = TempDir::new("database-page");
    let conn = open(&temp_dir.path().join("library.db")).unwrap();
    assert_eq!(differences(PAGE, &conn), Vec::<String>::new());
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    assert!(PAGE.contains(&format!("This page describes schema version {version} ")));
    let last_version = table_rows(section(PAGE, "## Versions")).pop().unwrap().0;
    assert_eq!(last_version, version.to_string(), "the last version's changes");
}

#[test]
fn the_pages_examples_run() {
    let temp_dir = TempDir::new("database-examples");
    let library_file = temp_dir.path().join("library.db");
    let conn = open(&library_file).unwrap();
    let picture_path = |name: &str| format!("/home/anna/Pictures/{name}");
    for (id, name, missing_since, trashed) in [
        (1, "beach.jpg", None, 0),
        (2, "sun.jpg", None, 0),
        (3, "alone.jpg", None, 0),
        (4, "lost.jpg", Some(1_700_000_000), 0),
        (5, "binned.jpg", Some(1_700_000_000), 1),
    ] {
        conn.execute(
            "INSERT INTO pictures (id, path, folder, size, mtime, fingerprint, missing_since, trashed)
             VALUES (?1, ?2, '/home/anna/Pictures', 1, 1, '', ?3, ?4)",
            rusqlite::params![id, picture_path(name), missing_since, trashed],
        )
        .unwrap();
    }
    conn.execute_batch(
        "INSERT INTO albums (id, name) VALUES (1, 'Trip'), (2, 'Sea');
         INSERT INTO album_pictures (album, picture, position) VALUES (1, 2, 1), (1, 1, 2), (1, 4, 3), (2, 1, 1);",
    )
    .unwrap();
    let expected_results = [
        vec![picture_path("sun.jpg"), picture_path("beach.jpg"), picture_path("lost.jpg")],
        vec!["Sea".to_string(), "Trip".to_string()],
        vec![picture_path("alone.jpg")],
        vec![picture_path("lost.jpg")],
    ];
    let examples: Vec<&str> =
        PAGE.split("```sql\n").skip(1).map(|rest| rest.split("```").next().unwrap()).collect();
    assert_eq!(examples.len(), expected_results.len());
    // As the page says: read-only, while another has it open.
    let reader =
        Connection::open_with_flags(&library_file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    for (sql, expected) in examples.iter().zip(expected_results) {
        let mut statement = reader.prepare(sql).unwrap_or_else(|e| panic!("{e}: {sql}"));
        let result: Vec<String> =
            statement.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(result, expected, "{sql}");
    }
}
