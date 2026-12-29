//! The texts against the code of the core and the window: see `tiph::testing::texts`.

#[test]
fn the_texts_and_the_code_agree() {
    let folder = env!("CARGO_MANIFEST_DIR");
    let text_keys = crate::keys::KEY_TABLE
        .iter()
        .flat_map(|key| [key.section_text_key, key.action_text_key])
        .filter(|text_key| !text_key.is_empty());
    let checks = tiph::testing::texts::Checks {
        app: &apertiph_core::APP,
        code: &[&format!("{folder}/src"), &format!("{folder}/core/src")],
        keys_made: &[
            "rotate.right_",
            "rotate.left_",
            "rotate.half_",
            "date.month_",
            "info.field.",
            "names.token.",
        ],
        other_keys: text_keys.map(str::to_string).collect(),
    };
    checks.run();
}
