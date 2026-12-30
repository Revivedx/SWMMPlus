//! Remerges with packages in the format of old versions of UKMM, and with broken ones, against a "game" of our own.

use std::{collections::BTreeMap, fs, path::PathBuf, sync::{Arc, Mutex}};

use roead::{
    byml::{map, Byml},
    sarc::{Sarc, SarcWriter},
};
use serde::Serialize;
use smartstring::alias::String;
use uk_content::{
    constants::Language,
    platform_prefixes,
    message::MessagePack,
    prelude::{Endian, Resource},
    resource::{MergeableResource, Recipe, ResourceData, SarcMap},
    util::{HashMap, IndexMap},
};
use uk_mod::{
    unpack::{ModReader, ModUnpacker},
    Manifest,
};
use uk_reader::ResourceReader;

const STATIC: &str = "Map/MainField/Static.smubin";
/// Its name in a package.
const STORED: &str = "Aoc/0010/Map/MainField/Static.mubin";
/// The DLC's second copy of the main field's units, and one of its files.
const FIELD: &str = "Pack/AocMainField.pack";
const UNIT: &str = "Map/MainField/A-1/A-1_TeraTree.sblwp";
/// Keeps the warnings, by the test game's name.
struct Warnings(Mutex<Vec<std::string::String>>);

static WARNINGS: Warnings = Warnings(Mutex::new(Vec::new()));

impl log::Log for Warnings {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            self.0.lock().unwrap().push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

const LISTS: [&str; 11] = [
    "FldObj_DLC_ShootingStarCollaborationAnchor", "KorokLocation", "LocationMarker", "LocationPointer", "NonAutoGenArea",
    "NonAutoPlacement", "RoadNpcRestStation", "StartPos", "StaticGrudgeLocation", "TeraWaterDisable", "TerrainHideCenterTag",
];

#[derive(Serialize)]
enum OldByml {
    Array(Vec<OldByml>),
    Hash(BTreeMap<&'static str, OldByml>),
    String(&'static str),
    Float(f32),
    I32(i32),
}

fn old_marker(x: f32) -> OldByml {
    let at = || OldByml::Hash([("X", OldByml::Float(x)), ("Y", OldByml::Float(1.0)), ("Z", OldByml::Float(2.0))].into());
    OldByml::Hash([("Rotate", at()), ("Translate", at()), ("UniqueName", OldByml::String("Test"))].into())
}

fn store(kind: &str, content: impl Serialize) -> Vec<u8> {
    let resource: IndexMap<_, _> = [(kind, content)].into_iter().collect();
    minicbor_ser::to_vec(&[("Mergeable", resource)].into_iter().collect::<IndexMap<_, _>>()).unwrap()
}

fn old_static(markers: OldByml) -> Vec<u8> {
    store("GenericByml", OldByml::Hash([("TargetPosMarker", markers)].into()))
}

fn write(path: PathBuf, data: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

/// What the files of the game and of the mods' packages (by their names there) become, by its name in the game. `api` is
/// the UKMM that the packages say they were made with. A mod's files in `Own/` are none of the game's.
fn remerge(name: &str, api: Option<&str>, game: (&str, Vec<u8>), mods: &[Vec<(&str, Vec<u8>)>]) -> Vec<u8> {
    let root = std::env::temp_dir().join(format!("swmm-test-old-{}-{name}", std::process::id()));
    let (content, aoc) = platform_prefixes(Endian::Little);
    let (path, data) = game;
    let dlc = path.starts_with("Map/MainField") || path == FIELD;
    let place = |root: PathBuf| root.join(if dlc { aoc } else { content }).join(path);
    fs::create_dir_all(root.join("game").join(content)).unwrap();
    write(place(root.join("game")), roead::yaz0::compress(data));
    let readers = mods
        .iter()
        .enumerate()
        .map(|(i, files)| {
            let dir = root.join(format!("mod{i}"));
            let api = api.map(|api| format!("api: {api}\n")).unwrap_or_default();
            write(
                dir.join("meta.yml"),
                format!(
                    "{api}name: {name} mod {i}\nversion: '1'\nauthor: Test\ncategory: Other\ndescription: ''\n\
                     platform: !Specific Switch\nurl: null\noption_groups: []\nmasters: {{}}\n"
                ),
            );
            let mut manifest = Manifest::default();
            if dlc { &mut manifest.aoc_files } else { &mut manifest.content_files }
                .insert(if path == FIELD { UNIT } else { path }.into());
            for (path, data) in files {
                if path.starts_with("Own/") {
                    manifest.content_files.insert((*path).into());
                }
                write(dir.join(path), data);
            }
            write(dir.join("manifest.yml"), serde_yaml::to_string(&manifest).unwrap());
            ModReader::open(&dir, vec![]).unwrap()
        })
        .collect();
    let dump = Arc::new(ResourceReader::from_unpacked_mod(root.join("game")).unwrap());
    ModUnpacker::new(dump, Endian::Little, Language::USen, readers, root.join("out")).unpack().unwrap();
    let merged = fs::read(place(root.join("out"))).unwrap();
    let merged = roead::yaz0::decompress_if(&merged).into_owned();
    fs::remove_dir_all(root).unwrap();
    merged
}

/// The points in the map's file once these are merged into it.
fn points(name: &str, mods: &[Vec<u8>]) -> Vec<i32> {
    let marker = |x: f32| -> Byml {
        let at = || -> Byml { map!("X" => Byml::Float(x), "Y" => Byml::Float(1.0), "Z" => Byml::Float(2.0)) };
        map!("Rotate" => at(), "Translate" => at(), "UniqueName" => Byml::String("Test".into()))
    };
    let mut file: HashMap<String, Byml> = LISTS.map(|key| (key.into(), Byml::Array(vec![]))).into_iter().collect();
    file.insert("TargetPosMarker".into(), Byml::Array(vec![marker(1.0), marker(2.0)]));
    let game = (STATIC, Byml::Map(file).to_binary(roead::Endian::Little));
    let mods: Vec<_> = mods.iter().map(|data| vec![(STORED, data.clone())]).collect();
    let merged = Byml::from_binary(remerge(name, Some("0.9.0"), game, &mods)).unwrap();
    let mut points: Vec<i32> = merged.as_map().unwrap()["TargetPosMarker"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_map().unwrap()["Translate"].as_map().unwrap()["X"].as_float().unwrap() as i32)
        .collect();
    points.sort();
    points
}

/// Before 0.15.0 a recipe's change was only what differed.
#[test]
fn old_recipe_keeps_the_rest() {
    let recipe = |items: &[(&str, u8)]| Recipe([("Normal0".into(), items.iter().map(|(n, c)| ((*n).into(), *c)).collect())].into_iter().collect());
    const PACK: &str = "Actor/Pack/Armor_002_Head.sbactorpack";
    const RECIPE: &str = "Actor/Recipe/Armor_002_Head.brecipe";
    let game = recipe(&[("Item_Ore_A", 1), ("Item_Ore_B", 2)]).into_binary(Endian::Little);
    let game = SarcWriter::new(roead::Endian::Little).with_file(RECIPE, game).to_binary();
    let change = MergeableResource::Recipe(Box::new(recipe(&[("Item_Ore_B", 5)])));
    let files = vec![
        ("Actor/Pack/Armor_002_Head.bactorpack", minicbor_ser::to_vec(&ResourceData::Sarc(SarcMap::from_binary(&game).unwrap())).unwrap()),
        (RECIPE, minicbor_ser::to_vec(&ResourceData::Mergeable(change)).unwrap()),
    ];
    let merge = |name, api, files: &[(&'static str, Vec<u8>)]| {
        let pack = remerge(name, api, (PACK, game.clone()), &[files.to_vec()]);
        Recipe::from_binary(Sarc::new(pack).unwrap().get_data(RECIPE).unwrap()).unwrap()
    };
    let merged = |name, api| merge(name, api, &files);
    let whole = recipe(&[("Item_Ore_A", 1), ("Item_Ore_B", 5)]);
    assert_eq!(merged("recipe-none", None), whole);
    assert_eq!(merged("recipe-13", Some("0.13.0")), whole);
    assert_eq!(merged("recipe-15", Some("0.15.0")), recipe(&[("Item_Ore_B", 5)]));
    // A full copy of the file is the whole recipe whatever the version: what it leaves out stays out.
    let copy = recipe(&[("Item_Ore_B", 5)]).into_binary(Endian::Little);
    let copy = vec![files[0].clone(), (RECIPE, minicbor_ser::to_vec(&ResourceData::Binary(copy)).unwrap())];
    assert_eq!(merge("copy-13", Some("0.13.0"), &copy), recipe(&[("Item_Ore_B", 5)]));
    assert_eq!(merge("copy-none", None, &copy), recipe(&[("Item_Ore_B", 5)]));
}

#[test]
fn old_change_is_merged() {
    let add = |x| old_static(OldByml::Array(vec![old_marker(1.0), old_marker(2.0), old_marker(x)]));
    assert_eq!(points("add", &[add(3.0), add(4.0)]), [1, 2, 3, 4]);
    assert_eq!(points("take", &[add(3.0), old_static(OldByml::Array(vec![old_marker(2.0)]))]), [2, 3]);
}

#[test]
fn one_mod_never_stops_the_others() {
    let good = || old_static(OldByml::Array(vec![old_marker(1.0), old_marker(2.0), old_marker(3.0)]));
    let old = "package is too old";
    let bad = [
        (old_static(OldByml::I32(5)), old),
        (store("GenericByml", OldByml::Array(vec![])), old),
        (store("AS", OldByml::I32(1)), old),
        (store("Tips", BTreeMap::<&str, i32>::new()), old),
        // (its reader panics at this one)
        (store("GenericByml", OldByml::Hash([("DLCRestartPos", OldByml::I32(1))].into())), old),
        (good()[..60].to_vec(), "Reinstalling the mod usually fixes this"),
        // (kept as another sort of file than the game's)
        (minicbor_ser::to_vec(&ResourceData::Sarc(SarcMap::default())).unwrap(), "most likely too old"),
        (minicbor_ser::to_vec(&ResourceData::Binary(vec![7; 40])).unwrap(), "most likely too old"),
        (vec![], "Reinstalling the mod usually fixes this"),
    ];
    let _ = log::set_logger(&WARNINGS);
    log::set_max_level(log::LevelFilter::Warn);
    for (i, (bad, why)) in bad.into_iter().enumerate() {
        let name = format!("bad{i}");
        assert_eq!(points(&name, &[bad, good()]), [1, 2, 3], "{i}");
        let warnings: Vec<_> = WARNINGS.0.lock().unwrap().iter().filter(|w| w.contains(&name) && w.contains(STORED)).cloned().collect();
        println!("{warnings:#?}");
        assert_eq!(warnings.len(), 1, "{i}");
        assert!(warnings[0].contains(why), "{}", warnings[0]);
    }
}

/// The same for the texts, which are merged on their own, and for a file that the game doesn't have.
#[test]
fn texts_and_own_files_that_cant_be_read_are_left_out() {
    const PACK: &str = "Pack/Bootup_USen.pack";
    let texts = |labels: &[(&str, &str)]| {
        let entries: Vec<_> = labels
            .iter()
            .map(|(label, text)| format!(r#""{label}":{{"attributes":"00000000","contents":[{{"text":"{text}"}}]}}"#))
            .collect();
        let msyt = format!(r#"{{"group_count":1,"atr1_unknown":4,"entries":{{{}}}}}"#, entries.join(","));
        MessagePack([("ActorType/Test".into(), serde_json::from_str(&msyt).unwrap())].into())
    };
    let message = Language::USen.message_path();
    let game = texts(&[("A_Name", "Old"), ("B_Name", "Same")]).into_binary(Endian::Little);
    let game = SarcWriter::new(roead::Endian::Little).with_file(message.as_str(), roead::yaz0::compress(game)).to_binary();
    let change = MergeableResource::MessagePack(Box::new(texts(&[("A_Name", "New")])));
    let change = minicbor_ser::to_vec(&ResourceData::Mergeable(change)).unwrap();
    // (another shape, no texts at all, and cut)
    let bad = [
        store("MessagePack", BTreeMap::from([("ActorType/Test", r#"{"entries":[]}"#)])),
        store("Tips", BTreeMap::<&str, i32>::new()),
        minicbor_ser::to_vec(&ResourceData::Binary(vec![7; 40])).unwrap(),
        change[..40].to_vec(),
    ];
    let mods: Vec<_> = bad
        .into_iter()
        .chain([change])
        .map(|data| vec![("Message/Msg_USen.product.sarc", data), ("Own/Test.byml", store("AS", OldByml::I32(1)))])
        .collect();
    let merged = remerge("texts", Some("0.13.0"), (PACK, game), &mods);
    let merged = Sarc::new(merged).unwrap().get_data(message.as_str()).unwrap().to_vec();
    let merged = MessagePack::from_binary(roead::yaz0::decompress(merged).unwrap()).unwrap();
    let text = |label: &str| format!("{:?}", merged.0["ActorType/Test"].entries[label].contents);
    assert!(text("A_Name").contains("New") && text("B_Name").contains("Same"));
}

/// uk-reader's list of the game's files lacks some that are in its packs. They stay in a pack that is built again.
#[test]
fn a_packs_files_that_arent_known_stay_the_games() {
    let sarc = |files: &[(&str, &[u8])]| {
        files.iter().fold(SarcWriter::new(roead::Endian::Little), |sarc, (name, data)| sarc.with_file(*name, data.to_vec())).to_binary()
    };
    let map = |pack: &[u8]| minicbor_ser::to_vec(&ResourceData::Sarc(SarcMap::from_binary(pack).unwrap())).unwrap();
    const AIR_WALL: &str = "Actor/Pack/AirWallCreatureDynamic_Dungeon056.sbactorpack";
    const PHYSICS: &str = "Actor/Physics/AirWallCreatureDynamic_Dungeon056.bphysics";
    let air_wall = roead::yaz0::compress(sarc(&[(PHYSICS, b"the wall")]));
    let dungeon = sarc(&[(AIR_WALL, &air_wall), ("NavMesh/CDungeon/Dungeon056/Dungeon056.shknm2", &roead::yaz0::compress(b"paths"))]);
    let texts = sarc(&[("Message/Msg_USpt.product.ssarc", b"Yes")]);
    let stored = |data: &[u8]| ("Actor/Pack/AirWallCreatureDynamic_Dungeon056.bactorpack", data.to_vec());
    let added = sarc(&[(PHYSICS, b"the wall"), ("Actor/New.bin", b"new")]);
    let new = minicbor_ser::to_vec(&ResourceData::Binary(b"new".to_vec())).unwrap();
    for (name, pack, game, more) in [
        ("pack", "Pack/Dungeon056.pack", &dungeon, vec![]),
        ("pack-texts", "Pack/Bootup_USpt.pack", &texts, vec![]),
        ("pack-cut", "Pack/Dungeon056.pack", &dungeon, vec![stored(&map(&air_wall)[..5])]),
        // (this one is the mod's, and what the mod doesn't change in it is the game's)
        ("pack-inner", "Pack/Dungeon056.pack", &dungeon, vec![stored(&map(&added)), ("Actor/New.bin", new.clone())]),
    ] {
        let changed = more.len() == 2;
        let files: Vec<_> = [(pack, map(game))].into_iter().chain(more).collect();
        let merged = remerge(name, None, (pack, game.clone()), &[files]);
        let (merged, game) = (Sarc::new(merged).unwrap(), Sarc::new(game.as_slice()).unwrap());
        assert_eq!(merged.len(), game.len(), "{name}");
        for file in game.files() {
            let data = merged.get_data(file.unwrap_name()).unwrap();
            if changed && file.unwrap_name() == AIR_WALL {
                let inner = Sarc::new(roead::yaz0::decompress(data).unwrap()).unwrap();
                assert_eq!((inner.get_data(PHYSICS), inner.get_data("Actor/New.bin")), (Some(&b"the wall"[..]), Some(&b"new"[..])));
            } else {
                assert_eq!(data, file.data(), "{name}");
            }
        }
    }
}

/// A package that changes the main field's units and doesn't name the pack that has them too.
#[test]
fn the_dlcs_pack_of_the_main_field_follows_its_units() {
    let pack = SarcWriter::new(roead::Endian::Little)
        .with_file(UNIT, roead::yaz0::compress(b"the game's trees"))
        .with_file("Map/MainField/A-2/A-2_TeraTree.sblwp", roead::yaz0::compress(b"other trees"))
        .to_binary();
    let changed = minicbor_ser::to_vec(&ResourceData::Binary(b"the mod's trees".to_vec())).unwrap();
    let files = vec![("Aoc/0010/Map/MainField/A-1/A-1_TeraTree.blwp", changed)];
    let merged = Sarc::new(remerge("field", None, (FIELD, pack), &[files])).unwrap();
    let get = |name| roead::yaz0::decompress(merged.get_data(name).unwrap()).unwrap();
    assert_eq!(get(UNIT), b"the mod's trees");
    assert_eq!(get("Map/MainField/A-2/A-2_TeraTree.sblwp"), b"other trees");
}
