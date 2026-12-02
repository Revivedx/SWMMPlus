<p align="center">
  <img src="assets/swmm.png" alt="SWMM" width="100%">
</p>

<h3 align="center">The mod manager for Savage Wind</h3>

<p align="center">
  Install, merge and play <i>The Legend of Zelda: Breath of the Wild</i> mods on
  <a href="https://github.com/Revivedx/SavageWindRecomp">Savage Wind</a>.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-0078D4?style=flat-square" alt="Platform: Windows and Linux">
  <img src="https://img.shields.io/badge/made%20with-Rust-B7410E?style=flat-square&logo=rust&logoColor=white" alt="Made with Rust">
  <img src="https://img.shields.io/badge/license-GPL--3.0-2EA44F?style=flat-square" alt="License: GPL-3.0">
</p>

---

## Features

- **Install anything.** Drop in a mod file or folder and SWMM takes care of the rest.
- **Browse GameBanana** and install mods without leaving the app.
- **Use many mods together.** Mods that change the same things are combined instead of overwriting each other.
- **Colour LUTs.** Browse the free LUTs of the [Free LUT Mega Vault](https://github.com/Hoggormino/free-lut-mega-vault),
  preview them on Savage Wind screenshots and turn one on in the game in one click.
- **Profiles** for different mod setups, with your own load order.
- **Your button icons stay.** When a mod brings its own button icons (HD texture packs often do), SWMM asks whether
  to use them or keep Savage Wind's, which match your keyboard or controller.
- **Updates itself.** SWMM+ tells you when a new version is out and updates in one click (or `swmm update`);
  your mods, profiles and settings stay.
- **Works on its own.** SWMM finds Savage Wind for you and never touches your game files.
- **Dark and light themes** in 10 languages.

## Getting started

1. Install SWMM from the latest [release](../../releases/latest): run the one-line install command, use the `.msi` installer, or download the `.zip`.
2. Open it. SWMM finds Savage Wind automatically, or you can pick it in **Settings**.
3. Add mods by dragging them onto the window or from the **Browse** page.
4. Press **Play**.

## A sharper world map

SWMM can make a mod with a sharper world map from your own game files: every map tile is cleaned with
[Real-ESRGAN](https://github.com/xinntao/Real-ESRGAN/releases) (the "ncnn Vulkan" download) and compressed again.

    swmm maphd <mod folder> --esrgan <realesrgan-ncnn-vulkan> [--scale 2]

It takes hours on a GPU and about 20 GB for its in-between images (`--work` sets where they go; a stopped run goes
on where it was). `--scale 2` stores the two closest zoom levels at twice the size, for windows above 1080p. Then
install the folder like any mod. The mod holds your game's map textures, so don't share it. `swmm --help` lists the
other options.

## Building

Install [Rust](https://rustup.rs), then run `build-windows.bat` on Windows or `build.sh` on Linux. The finished
app is placed in the `dist` folder.

## License and credits

SWMM is free software under the [GNU General Public License v3.0](LICENSE).

Built on [U-King Mod Manager](https://github.com/NiceneNerd/ukmm) by Caleb Smith and Ginger Chody. SWMM uses UKMM's
`uk-content`, `uk-mod`, `uk-reader` and `uk-util` crates directly, from the
[`swmm` branch of a UKMM fork](https://github.com/ustruct/ukmm/tree/swmm), which adds a few fixes SWMM needs. Icons
from
[Font Awesome Free](https://fontawesome.com). Title font *The Wild Breath of Zelda* by Chequered Ink.

SWMM is a fan project and isn't affiliated with Nintendo.
