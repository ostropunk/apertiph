# Languages

Every text that Apertiph shows is in a file here, one for each language. `en.toml` is English and has every text.
The others are translations of it. To add a language, see [Adding a language](#adding-a-language).

## How it works

Each text has a **key**, which says what the text is. The code holds only the keys, such as `t!("viewer.next")`.

```toml
# sv.toml
[viewer]
next = "Nästa bild"
of = "{index} av {count}"                                   # {name}: filled in by the code
[count]
pictures = { one = "{count} bild", other = "{count} bilder" }   # a number's forms
```

Here `next` under `[viewer]` is the key `viewer.next`.

**If a text is missing** in the language's file, the English one is used. If that is missing too, the key itself shows,
and the log says so. An empty text (`""`) counts as missing, so a file that is only half translated still works.

**Which language is used?** The first of these that is set:

1. `language = "sv"` in `~/.config/apertiph/settings.toml`
2. the system's language (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES` or `LANG`; `sv_SE.UTF-8` means `sv`)
3. English

Apertiph reads the setting and the files when it starts.

**Texts in another package:** a few texts about files and backups are in the package
[tiph](https://github.com/ostropunk/tiph/tree/main/languages), which Apertiph shares with another program. If a file here
has the same key, its text is used instead.

## Adding a language

1. Copy `en.toml` to `<code>.toml`, with the language's two-letter code: `de`, `fr` and so on.
2. Translate the texts to the right of each `=`. Keep every `{name}` as it is. You can move it within the sentence. Use the
   quotation marks and punctuation of your language.
3. Put the file in the right place:
   - **For yourself:** `~/.local/share/apertiph/languages/<code>.toml`. If the language is built in, your file goes over it.
     So a file with only a few keys changes only those texts.
   - **For everyone:** this folder. Also add the language to `BUILT_IN` in `core/src/lang.rs`.

For a language that is built in, `cargo test` checks that the file can be read, has only keys that English has, fills in the
same `{name}`s, and has the number forms that the language needs.

## Texts with a number

A text with a number has several forms, and `{count}` decides which one is used. English and Swedish have `one` and `other`.
Other languages also use `zero`, `two`, `few` or `many`. Polish has `one`, `few` and `many`, and Japanese only `other`. The
rules are [CLDR's](https://www.unicode.org/cldr/charts/latest/supplemental/language_plural_rules.html).

The function `form` in tiph's `src/lang.rs` chooses the form. A language that isn't there follows English's rule. If a form is
missing, `other` is used.

## Dates and decimals

These follow the system's settings, not the files here. The names of months and days come from `LC_TIME`, and the decimal mark
(`2,4 MB`) from `LC_NUMERIC`. So they are right on a system that is set up for the language.

`[date]` here, and `decimal_mark` under `[format]` in tiph, are used only if the system gives none.

## For those who write the code

- **Every text goes through `t!` or `tn!`:** `t!("section.key")`, `t!("section.key", name = value)`, or
  `tn!("section.key", n)` for a text with a number, which fills in `{count}`.
- **Never put a sentence together from pieces.** Give the whole sentence a key, so that each language can order it in its own
  way.
- **A key can be made in the code,** as in `t!(&format!("date.month_{m}"))`. Add its beginning to `keys_made` in
  `src/lang_tests.rs`.
- **`cargo test` fails** if the code asks for a key that English lacks, or if English has a text that no code asks for.
