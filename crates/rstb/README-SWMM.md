# rstb, as SWMM+ uses it

A thin layer over [rstb](https://github.com/GingerAvalanche/rstb-rust) (branch `chemical`, commit f579d05, MIT), which
works out how much memory each file of a mod takes in the game. The workspace's `Cargo.toml` puts it in place of that
repository for SWMM+ and for UKMM's `uk-mod` alike. rstb itself is still fetched from GitHub, nothing of it is copied
here.

The change, in `calc::estimate_from_slice_and_name`: rstb takes the contents of some files for granted and panics when a
mod's are laid out in another way, which stopped the whole merge. Animation info (`.baniminfo`) with a name where a
sword trail's data is expected gave "called `Result::unwrap()` on an `Err` value: TypeError("String", "Map")" (#33).
Such a file's size is now estimated from its length, rstb's own rule for when it can't look inside, and the log says
which file it was. Files rstb can read get the size they got before.

Drop this crate if rstb stops panicking.
