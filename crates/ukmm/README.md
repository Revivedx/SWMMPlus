# UKMM crates

`uk-content` with the crates it needs, and `uk-mod`, from [ustruct/UKMM](https://github.com/ustruct/UKMM) (branch `swmm`, commit
d6a36e8), GPL-3.0 like the rest of UKMM (LICENSE). SWMM+ builds these copies instead of the ones in that repository
(`[patch]` in the top `Cargo.toml`), so its fixes to how mods are merged live here. The crate's test files are left
out.

`uk-mod/data/zsdic`, the dictionary mods are packaged with, isn't here either: it was made from the game's own files.
`uk-mod/build.rs` takes it, checked by its SHA-256, from the checkout of UKMM's repository that Cargo already has for
`uk-reader`. Packages need those exact bytes, so another dictionary can't take its place.

Changes from d6a36e8:

- `actor/params/aiprog.rs`: an AI program's roots, demos, behaviours and queries keep their order when two are
  merged (they were collected in a `HashSet`, so each merge wrote them in another order, #30).
- `uk-mod/src/pack.rs`: packing a mod with big files needs far less memory (SWMMPlus#37). Every thread compresses with a
  compressor of its own, instead of waiting for the only one with its file in memory; a file that isn't merged is held
  once and compared with the game's without keeping that one; and at most 256 MB of files are worked on at a time.
- `uk-mod/src/unpack.rs`: merging the mods into the game's folder keeps to the same 256 MB of files at a time.
- `uk-content/src/resource.rs`: `from_binary` keeps the data it is given instead of copying it.
