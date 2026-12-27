// The dictionary mods are packaged with (data/zsdic in UKMM's own uk-mod). It was made from the game's files, so it isn't
// kept in this repository. Cargo already has it: uk-reader comes from the same commit of UKMM's repository, and Cargo
// downloads that repository whole. This finds uk-reader's folder, takes the file from the one beside it, and only
// accepts the exact bytes: with others, packages made before couldn't be read.
use std::{
    path::{Path, PathBuf},
    process::Command,
};

use sha2::{Digest, Sha256};

const SHA256: &str = "e0410c5721898d834aa172c82b850285b9d08a25134d29356be80e91c75d85fe";

/// uk-reader's folder, asked to Cargo. First without the network: what this build needs is already on the disk.
fn uk_reader(workspace: &Path) -> Result<PathBuf, String> {
    let mut why = String::new();
    for offline in [true, false] {
        let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or("cargo".into()));
        cargo.args(["metadata", "--format-version", "1", "--locked", "--filter-platform"]);
        cargo.arg(std::env::var("TARGET").unwrap()).arg("--manifest-path").arg(workspace.join("Cargo.toml"));
        if offline {
            cargo.arg("--offline");
        }
        let out = cargo.output().map_err(|e| format!("cargo metadata didn't start: {e}"))?;
        if !out.status.success() {
            why += &String::from_utf8_lossy(&out.stderr);
            continue;
        }
        let metadata: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
        return metadata["packages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["name"] == "uk-reader")
            .and_then(|p| Path::new(p["manifest_path"].as_str()?).parent().map(Path::to_path_buf))
            .ok_or_else(|| "uk-reader isn't among the packages of this build".into());
    }
    Err(format!("cargo metadata failed:\n{why}"))
}

fn dictionary(workspace: &Path) -> Result<Vec<u8>, String> {
    let reader = uk_reader(workspace)?;
    // (the second is where tools that keep each package of a repository in a folder of its own put it)
    let places = ["../uk-mod/data/zsdic", "../uk-mod-0.17.1/data/zsdic"].map(|p| reader.join(p));
    let data = places
        .iter()
        .find_map(|p| std::fs::read(p).ok())
        .ok_or_else(|| format!("there is no {} nor {}", places[0].display(), places[1].display()))?;
    let hash: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    match hash == SHA256 {
        true => Ok(data),
        false => Err(format!("the one beside {} is another file (SHA-256 {hash})", reader.display())),
    }
}

fn main() {
    let workspace = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../..");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", workspace.join("Cargo.lock").display());
    let data = dictionary(&workspace).unwrap_or_else(|why| {
        panic!("UKMM's packaging dictionary (crates/uk-mod/data/zsdic of github.com/NiceneNerd/ukmm) wasn't found: {why}")
    });
    std::fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("zsdic"), data).unwrap();
}
