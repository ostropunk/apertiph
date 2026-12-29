# Names in the code

A good name saves everyone who reads the code from looking things up. The test for each name: **someone who sees only the name, where it is
used, can say what it is or does.**

## The rules

- **A function says what it does, and to what:** `save_edits`, not `keep`. If it returns something, the name says what: `nearest_town`.
- **A yes or no starts with `is_`, `has_`, `can_`** or a verb like them, such as `needs_`. Asking never changes anything.
- **A function that both changes and returns something is named after the change.**
- **A constant says what it limits,** and its unit if the type doesn't: `LINE_REACH_PX`.
- **A type says what it is:** `AddToAlbumResult`, not `Outcome`.
- **A variable says what it holds,** also in a short closure. Only what every programmer reads at once is short: `x`, `y`, `w` and `h`, `i` for a
  counter, `e` for an error, `conn` for the open library.
- **What it is for, not how it works.** No metaphors.

A test, `no_name_in_the_code_is_vague`, refuses names that are only a vague word, such as `what`, `done` or `gone`.

## One thing, one word

| For | The word |
|---|---|
| An image file, in the library or on the screen | `picture`. The decoded pixels are an `image` |
| A folder that the user added to the library | `root`. Any other is a `folder` |
| Ratings, favourites, tags and albums | `marks` |
| A picture's row in the library | `entry` |
| A picture's place in an album | `membership` |
| An album in another one | `sub_album`. “Comics › Hero” is its `full_name` |
| Rotating | `turn`, by a number of `quarter_turns` |
| The drawing on top of a picture | `edits`. One thing in it is an `item` |
| A file that belongs to a picture and lies beside it | `sidecar` |
| A place on earth | `place`. On the screen it is a `position` or a `point` |
| The pictures that the user has chosen in the grid | `chosen`, never `selected` |
| What the grid shows | `view`. The whole page is the `library_page` |
| The small picture in the grid | `thumbnail` |
| A message that shows for a while | `toast` |
| A picture that is in the library, but whose file isn't there | `missing` |
| A picture that isn't in any of the library's folders | `outside` |
| Pointing out where a missing picture's file is now | `relink` |

## Names that others see

These have to say what they are too, but a new name for one of them breaks something that a user has written or saved:

- commands and their options, settings in `settings.toml`, and D-Bus members
- fields in the export file, and tables and columns in the library
- the keys in the language files, as users can add languages of their own
- the CSS classes that a user's stylesheet can use

The name in the code can change if the outside name is kept, for example with `#[serde(rename = "…")]`.
