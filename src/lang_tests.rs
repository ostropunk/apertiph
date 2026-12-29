//! The texts against the code of the core and the window: see `tiph::testing::texts`.

#[test]
fn the_texts_and_the_code_agree() {
    let folder = env!("CARGO_MANIFEST_DIR");
    let keys = crate::keys::KEYS.iter().flat_map(|k| [k.section, k.what]).filter(|k| !k.is_empty());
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
        other_keys: keys.map(str::to_string).collect(),
    };
    checks.run();
}
