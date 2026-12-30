# UKMM crates

`uk-content` with the crates it needs, and `uk-mod`, from [UKMM](https://github.com/NiceneNerd/ukmm) (commit c0eae84) with
the fixes fud made to them for SWMM (branch `swmm` of ustruct/ukmm, commit d6a36e8), GPL-3.0 like the rest of UKMM
(LICENSE). SWMM+ builds these copies instead of the ones in UKMM's repository (`[patch]` in the top `Cargo.toml`), so its
fixes to how mods are merged live here. The crate's test files are left out.

`uk-reader` and `uk-util` come straight from UKMM's repository, at c0eae84: fud's branch had not changed them. That branch
is no longer online.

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
- `uk-content/src/stored.rs` (new), and `uk-mod/src/unpack.rs`, which reads the mods' files with it: packages made with
  an old UKMM are read (SWMMPlus#43). BYML maps under their old name, `Hash`; model lists without numbers; the former
  `CookData`, `LevelSensor` and `StatusEffectList`; recipes that hold only what changes; and a change to a file that had
  no type of its own yet, like `MainField/Static`. What can't be read (the animation sequences of before UKMM 0.17.0, the
  texts of 0.13.0) is left out, with a line that says why, and one mod's file no longer stops the whole merge.
- `uk-mod/src/unpack.rs`: a file of a pack that the merge can't build stays as it is in the game's pack. `uk-reader`'s
  list of the game's files lacks two of `Dungeon056.pack` and the Thai and Brazilian texts, which were lost.
- `uk-mod/src/unpack.rs`: a package that changes the units of the DLC's main field always counts `AocMainField.pack`,
  which has them too, as one of its files. Old packages don't name it, and it kept the units of before.
