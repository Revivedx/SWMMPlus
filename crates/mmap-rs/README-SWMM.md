# mmap-rs, as SWMM+ uses it

This is [mmap-rs](https://github.com/StephanvanSchaik/mmap-rs) 0.6.1 (Apache-2.0 or MIT, `LICENSE-APACHE`,
`LICENSE-MIT`), which UKMM's `uk-mod` maps packaged mods with, with one change. The workspace's `Cargo.toml` puts it
in place of the crates.io release (`[patch.crates-io]`).

The change, in `src/os_impl/windows.rs` (`MmapOptions::map`): a read-only map of a file is made shared
(`FILE_MAP_READ`) instead of private (`FILE_MAP_COPY`). Windows charges a private view's whole size to the commit
limit even when nothing is written, so opening a packaged mod of about 20 GB failed with "The paging file is too
small for this operation to complete" (0x800705AF, SWMM+ issue #6). A shared read-only view charges nothing. Other
platforms are unchanged: Linux and macOS don't charge a private read-only file mapping up front.

Drop this copy if mmap-rs or `uk-mod` changes how packaged mods are mapped.
