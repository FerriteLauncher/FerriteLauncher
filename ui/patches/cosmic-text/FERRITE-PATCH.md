# cosmic-text 0.19.0, patched for Ferrite

This is the published cosmic-text 0.19.0 (MIT OR Apache-2.0, by System76;
see LICENSE-MIT and LICENSE-APACHE) with its tests, benches, examples and
test fonts left out, and one change in `src/font/system.rs`, marked
"Ferrite patch".

## The change

`FontSystem::get_font_matches` ranks every installed font face for each
new text style (family, weight, stretch, style). For each face whose weight
differs from the style's, it opened the face's file to read its `wght`
axis, so a window that draws three weights opened every font file three
times before its first frame. On a desktop with about 2,000 font faces
that is about 40 ms per weight (memory-mapping and unmapping each file).

The patch keeps each face's weight axis range in `FontSystem` after it has
been read once (cleared, like the match cache, when the font database is
changed), so later styles find it without opening the file. Which faces
match is unchanged: the same axis range is compared with the same weight.

## Checked

- cosmic-text's own test suite passes with the patched file.
- ferrite-ui's window appeared in a median of 273 ms instead of 348 ms
  (release build, headless sway, 1,950 font faces).

## Updating

When gpui moves to another cosmic-text, check whether `FontMatchKey::new`
still opens the face's file for every style. If it does, copy the new
release's `Cargo.toml` (without its `[[test]]` and `[[bench]]` targets),
license files and `src/`, and apply the change again; if not, delete this
directory and the `[patch.crates-io]` entry in `ui/Cargo.toml`.
