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
- **Character editor.** Make your own hero on the **Character** page and put them in the game in one click: hair,
  face, eyes, eyebrows, skin, beards, glasses and body, with any colour, or your own hair model (`.glb`, `.gltf`,
  `.obj`) and pictures. Play as another race, with body type A or B, or as one of the game's characters.
- **Wii U mods too.** Models and their animations, textures, layouts, fonts, sounds, physics and effects made for
  the Wii U game are converted for Savage Wind when you install the mod.
- **Mods with code.** Mods that bring a code module (`exefs/subsdk9`, such as Navi) or patches to the game's code
  (`.pchtxt`, `.ips`) install like any other, and Savage Wind builds their code on your PC. They have to be made for
  version 1.9.0 of the game. Needs Savage Wind 0.7.2 or later.
- **Colour LUTs.** Browse the free LUTs of the [Free LUT Mega Vault](https://github.com/Hoggormino/free-lut-mega-vault)
  folder by folder, or add your own, preview them on Savage Wind screenshots and turn one on in the game in one click.
- **Profiles** for different mod setups, with your own load order. Share one as a modpack file, or import one.
- **See which mods clash.** The mod info panel lists the mods that change the same files and which one wins.
- **Compatibility page.** Test a mod file before installing it, and see how the most downloaded Wii U mods convert.
- **Your button icons stay.** When a mod brings its own button icons (HD texture packs often do), SWMM asks whether
  to use them or keep Savage Wind's, which match your keyboard or controller.
- **Updates itself.** SWMM+ tells you when a new version is out and updates in one click (or `swmm update`);
  your mods, profiles and settings stay.
- **Works on its own.** SWMM finds Savage Wind for you and never touches your game files, extracted or in a
  `.nup` file.
- **Dark and light themes** in 10 languages.

## What you need

- **Savage Wind**, set up with your own copy of the game, version 1.9.0. SWMM+ reads the same game files Savage Wind
  plays from, and there is nothing to choose in SWMM+:
  - **Extracted folders:** `exefs` and `romfs`, and `aoc1` and `aoc2` if you have the DLC.
  - **A NUP file (`.nup`):** version 1.9.0 with its update in it, and both DLC or none. Needs Savage Wind newer than
    0.7.2 and SWMM+ 1.4.0 or later. Keep the file where it is: if you move or rename it, choose it again in Savage Wind
    Configuration.
- **For mods that change or add DLC files:** the game's DLC.

SWMM+ comes with no game files and can't get them for you.

## Getting started

1. Install SWMM+ from the latest [release](../../releases/latest): run the one-line install command, use the `.msi` installer, or download the `.zip`.
2. Open it. SWMM+ finds Savage Wind automatically, or you can pick it in **Settings**.
3. Add mods by dragging them onto the window or from the **Browse** page.
4. Press **Play**.

## Your own character

Open the **Character** page. It shows your character in 3D while you change it.

- **Race:** Hylian, Sheikah, Gerudo, Zora, Rito, Goron or Korok. All but Gorons and Koroks come in type A and type B.
  Hylians, Sheikah and Gerudo can be made from scratch with the other tabs; in every race you can also be one of the
  game's own characters, in their clothes or, except for Gorons and Koroks, in Link's armour.
- **Put in the game** adds it to your profile as the mod "My character". **Take out of the game** brings Link back.
  Your game files don't change.

SWMM+ makes it from your own copy of the game, so don't share the finished mod: it holds the game's models. The saved
character is a small file with only your choices. Height, movements and voice stay Link's.

## A sharper world map

SWMM+ can make a mod with a sharper world map from your own game files: every map tile is cleaned with
[Real-ESRGAN](https://github.com/xinntao/Real-ESRGAN/releases) (the "ncnn Vulkan" download) and compressed again.

    swmm maphd <mod folder> --esrgan <realesrgan-ncnn-vulkan> [--scale 2]

It takes hours on a GPU and about 20 GB for its in-between images (`--work` sets where they go; a stopped run goes
on where it was). `--scale 2` stores the two closest zoom levels at twice the size, for windows above 1080p. Then
install the folder like any mod. The mod holds your game's map textures, so don't share it. `swmm --help` lists the
other options.

## Building

Install [Rust](https://rustup.rs), then run `build-windows.bat` on Windows or `build.sh` on Linux. The finished
app is placed in the `dist` folder.

On Nix or NixOS, `nix run github:Revivedx/SWMMPlus` builds and starts it, and `nix develop` opens a development
shell. The flake comes from SWMM, where [Supersonic2510](https://github.com/Supersonic2510) added it.

## License and credits

SWMM+ is free software under the [GNU General Public License v3.0](LICENSE).

Built on [U-King Mod Manager](https://github.com/NiceneNerd/ukmm) by Caleb Smith and Ginger Chody. SWMM+ uses UKMM's
`uk-content`, `uk-mod`, `uk-reader` and `uk-util` crates directly, from the
[`swmm` branch of a UKMM fork](https://github.com/ustruct/ukmm/tree/swmm), which adds a few fixes SWMM+ needs. Icons
from
[Font Awesome Free](https://fontawesome.com). Title font *The Wild Breath of Zelda* by Chequered Ink.

SWMM+ is a fork of [SWMM](https://github.com/ustruct/SWMM) by fud. Its Wii U converter (models and animations,
textures, layouts, fonts, sounds, Havok physics, effects, texts, xlink and actor sizes, with the tables of the
game's files it uses) comes from SWMM 0.2.6, and so do several fixes from SWMM 0.1.8 to 0.2.6: profiles merged again
when their mods changed, the mod folder moving with the storage folder, merges that wait for a busy file, the right
mod picked from a download that bundles patches, the game data folder setting and the code patch notice. SWMM+ 1.1.1
ports more of SWMM 0.2.6: keeping only what a mod really changes, the shared files view, modpacks, the crash helper,
save backups, UKMM packages made for Wii U, the Switch / Wii U filter in Browse, and the Compatibility page with fud's
test results. Those commits carry fud's name.

The colour LUTs come from the [Free LUT Mega Vault](https://github.com/Hoggormino/free-lut-mega-vault) by
Hoggormino. SWMM+ ships none of them: it downloads the one you pick, on your PC, from that repository. The preview
pictures are our own screenshots of Savage Wind.

SWMM+ is a fan project and isn't affiliated with Nintendo.
