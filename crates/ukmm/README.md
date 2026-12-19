# UKMM crates

`uk-content` and the crates it needs, from [ustruct/UKMM](https://github.com/ustruct/UKMM) (branch `swmm`, commit
d6a36e8), GPL-3.0 like the rest of UKMM (LICENSE). SWMM+ builds these copies instead of the ones in that repository
(`[patch]` in the top `Cargo.toml`), so its fixes to how mods are merged live here. The crate's test files are left
out.

Changes from d6a36e8:

- `actor/params/aiprog.rs`: an AI program's roots, demos, behaviours and queries keep their order when two are
  merged (they were collected in a `HashSet`, so each merge wrote them in another order, #30).
