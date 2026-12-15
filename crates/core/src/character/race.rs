//! The other peoples of Hyrule. The game gives their bones the same names as Link's, so a whole villager can be fitted
//! to his skeleton and moved by his animations, with the materials it came with.

use std::{collections::HashMap, sync::Arc};

use anyhow_ext::{Context, Result};
use rayon::prelude::*;

use super::{
    face::{self, SKIN_LIGHT},
    game::{Choice, Game},
    image::Image,
    look::{Body, Figure, Kind, Race, Rgb},
    math::*,
    mesh,
};
use crate::{
    bfres::model::{Material, Model, Shape, UserData, UserValue, VertexBuffer},
    tex::bntx::Texture,
};

/// What starts the name of every material that comes from a race's model.
pub const MARK: &str = "Mt_Race_";

/// The colour of the chest's cloth unless the player picks another: Link's underwear.
pub const BAND: Rgb = [62, 78, 92];

/// Which part of the body a triangle is, for the armour to hide it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Zone {
    Head,
    Upper,
    Lower,
}

const ZONES: [(Zone, &str, &[&str]); 3] = [
    (Zone::Head, "H", &[]),
    (Zone::Upper, "U", &["G_Upper", "G_UpperBeltSet", "G_Upper_Belt_A", "G_Upper_Belt_C"]),
    (Zone::Lower, "L", &["G_Lower"]),
];

struct Known {
    id: &'static str,
    race: Race,
    kind: Kind,
    label: &'static str,
    /// The game colours some of these at run time: what the light shows of `const_color1` and on.
    paint: &'static [Rgb],
}

const fn k(id: &'static str, race: Race, kind: Kind, label: &'static str, paint: &'static [Rgb]) -> Known {
    Known { id, race, kind, label, paint }
}

// No children, and not Beedle: his backpack is part of him.
const KNOWN: &[Known] = {
    use Kind::*;
    use Race::*;
    &[
        k("Npc_Zelda_Miko", Hylian, B, "Zelda", &[]),
        k("Npc_King_Ghost", Hylian, A, "King Rhoam", &[]),
        k("Npc_King_Vagrant", Hylian, A, "Old Man", &[]),
        k("Npc_Hylia_Carpenter_000", Hylian, A, "Bolson", &[]),
        k("Npc_Hylia_Carpenter_001", Hylian, A, "Hudson", &[]),
        k("Npc_Hylia_Drag", Hylian, A, "Vilia", &[]),
        k("Npc_Hylia_Dyer", Hylian, A, "Sayge", &[]),
        k("Npc_Shiekah_Heir", Sheikah, B, "Paya", &[]),
        k("Npc_Scientist_M_000", Sheikah, A, "Robbie", &[]),
        k("Npc_Shiekah_Escort_000", Sheikah, A, "Sheikah guard 1", &[]),
        k("Npc_Shiekah_Escort_001", Sheikah, A, "Sheikah guard 2", &[]),
        k("Npc_Shiekah_Artist", Sheikah, A, "Pikango", &[]),
        k("Npc_Shiekah_Maharishi", Sheikah, A, "Monk", &[]),
        k("Npc_Gerudo_Hero", Gerudo, B, "Urbosa", &[]),
        k("Npc_Gerudo_General", Gerudo, B, "Buliara", &[]),
        k("Npc_Gerudo_Champion", Gerudo, B, "Champion", &[]),
        k("Npc_Gerudo_Jolien", Gerudo, B, "Merchant", &[]),
        k("Npc_Gerudo_Shopkeeper_000", Gerudo, B, "Shopkeeper 1", &[]),
        k("Npc_Gerudo_Shopkeeper_001", Gerudo, B, "Shopkeeper 2", &[]),
        k("UMii_Zora_BodyC_M_000", Zora, A, "Zora 1", &[[70, 130, 200]]),
        k("UMii_Zora_BodyS_M_000", Zora, A, "Zora 2", &[[60, 160, 160]]),
        k("UMii_Zora_BodyC_X_000", Zora, A, "Zora 3", &[[90, 110, 190]]),
        k("Npc_Zora_Prince", Zora, A, "Sidon", &[]),
        k("Npc_Zora_Priest", Zora, A, "Muzu", &[]),
        k("UMii_Zora_BodyC_W_000", Zora, B, "Zora 1", &[[220, 110, 150]]),
        k("UMii_Zora_BodyS_W_000", Zora, B, "Zora 2", &[[130, 110, 210]]),
        k("Npc_Zora_Hero", Zora, B, "Mipha", &[]),
        k("UMii_Rito_BodyC_M_000", Rito, A, "Rito 1", &[]),
        k("Npc_Rito_Hero", Rito, A, "Revali", &[]),
        k("Npc_Rito_Teba", Rito, A, "Teba", &[]),
        k("Npc_Rito_Hearts", Rito, A, "Harth", &[]),
        k("Npc_Rito_Musician", Rito, A, "Kass", &[]),
        k("UMii_Rito_BodyC_W_000", Rito, B, "Rito 1", &[]),
        k("Npc_Rito_Saki", Rito, B, "Saki", &[]),
        k("UMii_Goron_BodyC_M_000", Goron, A, "Goron", &[]),
        k("UMii_Goron_BodyC_X_000", Goron, A, "Goron elder", &[]),
        k("Npc_Goron_Hero", Goron, A, "Daruk", &[]),
        k("Npc_Goron_HeroDescendants", Goron, A, "Yunobo", &[]),
        k("Npc_Goron_Darnia", Goron, A, "Bludo", &[]),
        k("Npc_Korogu_M_000", Korok, A, "Korok 1", &[]),
        k("Npc_Korogu_M_001", Korok, A, "Korok 2", &[]),
        k("Npc_Korogu_M_002", Korok, A, "Korok 3", &[]),
        k("Npc_Korogu_M_003", Korok, A, "Korok 4", &[]),
        k("Npc_Korogu_M_004", Korok, A, "Korok 5", &[]),
        k("Npc_Korogu_M_005", Korok, A, "Korok 6", &[]),
        k("Npc_Korogu_M_006", Korok, A, "Korok 7", &[]),
        k("Npc_Korogu_M_007", Korok, A, "Korok 8", &[]),
        k("Npc_Korogu_M_008", Korok, A, "Korok 9", &[]),
        k("Npc_Korogu_Minister", Korok, A, "Hestu", &[]),
    ]
};

/// Looks made when there were others in the list go back to one that's there.
pub fn known(body: &mut Body) {
    if body.model.as_ref().is_some_and(|m| KNOWN.iter().all(|k| k.id != m)) {
        let same = |k: &&Known| k.race == body.race && (k.kind == body.kind || !k.race.has_kinds());
        let other = (!body.race.human()).then(|| KNOWN.iter().find(same)).flatten();
        body.model = other.map(|k| k.id.to_string());
        body.colours.clear();
    }
}

impl Game {
    /// The whole bodies of a race the game has.
    pub fn bodies(&self, race: Race, kind: Kind) -> Vec<Choice> {
        KNOWN
            .iter()
            .filter(|n| n.race == race && (n.kind == kind || !race.has_kinds()) && self.has(n.id))
            .map(|n| Choice { id: n.id.into(), label: n.label.into(), group: "Bodies" })
            .collect()
    }
}

/// A villager's model fitted to Link, to be put in his.
pub struct Fitted {
    pub shapes: Vec<(Shape, VertexBuffer)>,
    pub materials: Vec<Material>,
    /// Each material's colours as the game mixes them, for the editor's picture.
    pub pictures: HashMap<String, Arc<Image>>,
    /// Bones that must be able to hold a shape by themselves.
    rigid: Vec<u16>,
    /// The colour of the hands, for the skin the armours show.
    pub skin: Rgb,
    /// The colours that can be changed, as the game shows them when nobody has.
    pub slots: Vec<Rgb>,
}

const CONSTS: [&str; 6] = ["const_color0", "const_color1", "const_color2", "const_color3", "const_color4", "const_color5"];

fn param(m: &Material, name: &str) -> Option<V3> {
    let p = m.params.iter().find(|p| p.name == name)?;
    let at = |k: usize| {
        let o = p.offset as usize + k * 4;
        Some(f32::from_le_bytes(m.param_data.get(o..o + 4)?.try_into().ok()?))
    };
    Some([at(0)?, at(1)?, at(2)?])
}

fn set_param(m: &mut Material, name: &str, c: V3) {
    let Some(o) = m.params.iter().find(|p| p.name == name).map(|p| p.offset as usize) else { return };
    for (k, x) in c.iter().enumerate() {
        if let Some(b) = m.param_data.get_mut(o + k * 4..o + k * 4 + 4) {
            b.copy_from_slice(&x.to_le_bytes());
        }
    }
}

/// A shader option that is a number; the game leaves out those that are 0.
fn option(m: &Material, name: &str) -> i32 {
    m.shader_assign.options.iter().find(|o| o.0 == name).and_then(|o| o.1.parse().ok()).unwrap_or(0)
}

/// The numbers of the colours a material really mixes into what is seen.
fn used_colours(m: &Material) -> Vec<usize> {
    fn walk(m: &Material, id: i32, out: &mut Vec<usize>, depth: u8) {
        match id {
            100..=105 => out.push(id as usize - 100),
            200..=207 if depth < 9 => {
                let n = match option(m, &format!("uking_color{}_calc_type", id - 200)) {
                    1 | 2 => 2,
                    4 | 9 => 3,
                    6 | 11 => 4,
                    _ => 1,
                };
                for s in &["A", "B", "C", "D"][..n] {
                    walk(m, option(m, &format!("uking_color{}_{s}", id - 200)), out, depth + 1);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(m, option(m, "uking_albedo_color"), &mut out, 0);
    out.sort_unstable();
    out.dedup();
    out
}

struct Step {
    kind: i32,
    from: [i32; 4],
}

/// One of the shader's numbers: a picture, a colour of the material or a sum made before.
fn value(id: i32, steps: &[Step], consts: &[V3; 6], tex: &dyn Fn(usize) -> V3, depth: u8) -> V3 {
    let times = |a: V3, b: V3| -> V3 { std::array::from_fn(|k| a[k] * b[k]) };
    match id {
        0..=15 => tex(id as usize),
        100..=105 => consts[id as usize - 100],
        200..=207 if depth < 9 => {
            let s = &steps[id as usize - 200];
            let v = |k: usize| value(s.from[k], steps, consts, tex, depth + 1);
            match s.kind {
                1 => add(v(0), v(1)).map(|x| x.min(1.)),
                2 => times(v(0), v(1)),
                4 => {
                    let (a, b, c) = (v(0), v(1), v(2));
                    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * c[k])
                }
                9 => times(times(v(0), v(1)), v(2)),
                11 => times(times(v(0), v(1)), times(v(2), v(3))),
                // Koroks: one colour where the picture is white and the other where it's black.
                6 if s.from[2] == s.from[0] => {
                    let (a, b, d) = (v(0), v(1), v(3));
                    std::array::from_fn(|k| a[k] * b[k] + (1. - a[k]) * d[k])
                }
                _ => v(0),
            }
        }
        400 => [0.; 3],
        _ => [1.; 3],
    }
}

/// What the shader makes of a material's pictures and colours.
fn mix(m: &Material, images: &HashMap<String, Arc<Image>>) -> Option<Image> {
    let all: Vec<Option<&Arc<Image>>> = m.textures.iter().map(|t| images.get(t)).collect();
    let first = (*all.first()?)?;
    let (w, h) = (first.w.min(1024), first.h.min(1024));
    let steps: Vec<Step> = (0..8)
        .map(|i| Step {
            kind: option(m, &format!("uking_color{i}_calc_type")),
            from: ["A", "B", "C", "D"].map(|s| option(m, &format!("uking_color{i}_{s}"))),
        })
        .collect();
    let consts: [V3; 6] = CONSTS.map(|n| param(m, n).unwrap_or([1.; 3]));
    let albedo = option(m, "uking_albedo_color");
    // The masks are plain numbers; only the colour pictures are sRGB.
    let srgb: Vec<bool> = m.textures.iter().map(|t| t.contains("_Alb")).collect();
    let mut out = Image::new(w, h, [0, 0, 0, 255]);
    out.px.par_iter_mut().enumerate().for_each(|(i, p)| {
        let (u, v) = (((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32);
        let tex = |n: usize| -> V3 {
            let Some(Some(t)) = all.get(n) else { return [1.; 3] };
            let s = t.sample(u, v);
            if srgb[n] { [s[0], s[1], s[2]].map(|x| x.powf(2.2)) } else { [s[0], s[1], s[2]] }
        };
        let c = face::srgb(value(albedo, &steps, &consts, &tex, 0).map(|x| x.clamp(0., 1.)));
        *p = [c[0], c[1], c[2], 255];
    });
    Some(out)
}

/// Turns every colour around the wheel, `turn` from -1 to 1.
pub fn hue(i: &mut Image, turn: f32) {
    let (s, c) = (turn * std::f32::consts::PI).sin_cos();
    let (a, b) = ((1. - c) / 3., s / 3f32.sqrt());
    let m = [[c + a, a - b, a + b], [a + b, c + a, a - b], [a - b, a + b, c + a]];
    for p in &mut i.px {
        let v = [p[0] as f32, p[1] as f32, p[2] as f32];
        for k in 0..3 {
            p[k] = (0..3).map(|j| m[k][j] * v[j]).sum::<f32>().clamp(0., 255.) as u8;
        }
    }
}

/// How what's around one bone goes from the villager to Link.
#[derive(Clone, Copy)]
struct Carry {
    from: V3,
    to: V3,
    scale: V3,
}

impl Carry {
    fn point(&self, p: V3) -> V3 {
        std::array::from_fn(|k| self.to[k] + (p[k] - self.from[k]) * self.scale[k])
    }
}

/// The two skeletons, side by side.
struct Pair<'a> {
    link: &'a Model,
    other: &'a Model,
    to: Vec<M34>,
    from: Vec<M34>,
    /// The size of one against the other, and the same for the girth.
    size: f32,
    wide: f32,
    head: f32,
}

impl<'a> Pair<'a> {
    fn new(link: &'a Model, other: &'a Model, bulk: f32) -> Result<Self> {
        let (to, from) = (mesh::rest(&link.skeleton), mesh::rest(&other.skeleton));
        let mut p = Self { link, other, to, from, size: 1., wide: 1., head: 1. };
        let (a, b) = p.both("Head").context("no head")?;
        p.size = a[1] / b[1].max(0.01);
        // The arms hang from Link's shoulders: the widest races have to be slimmer for them to come out.
        let slim = p.both("Arm_1_L").map_or(1., |(a, b)| (a[0] / (b[0] * p.size).max(0.05)).clamp(0.2, 1.));
        p.wide = p.size * slim.powf(0.62) * (1. + bulk * 0.45);
        // Children have big heads, but on a body this tall they'd be huge.
        p.head = (p.size * slim.powf(0.3)).min(1.1);
        // A Korok grows to Link's height, but what it has over the head would make it much taller.
        if p.size > 2. {
            p.head = 1.05;
            p.wide *= 0.85;
        }
        Ok(p)
    }

    fn index(m: &Model, name: &str) -> Option<usize> {
        m.skeleton.bones.iter().position(|b| b.name == name)
    }

    /// Where a bone is in Link and in the other.
    fn both(&self, name: &str) -> Option<(V3, V3)> {
        Some((self.to[Self::index(self.link, name)?].pos(), self.from[Self::index(self.other, name)?].pos()))
    }

    /// How much longer Link's is from one bone to the next.
    fn length(&self, a: &str, b: &str, axis: usize) -> f32 {
        self.ratio(a, b, axis).unwrap_or(self.size)
    }

    fn ratio(&self, a: &str, b: &str, axis: usize) -> Option<f32> {
        let (a, b) = (self.both(a)?, self.both(b)?);
        let d = [(a.0[axis] - b.0[axis]).abs(), (a.1[axis] - b.1[axis]).abs()];
        (d[1] > 1e-3).then(|| d[0] / d[1])
    }

    /// The nearest bone upwards that Link has too.
    fn known(&self, mut b: usize) -> usize {
        loop {
            let bone = &self.other.skeleton.bones[b];
            if Self::index(self.link, &bone.name).is_some() || bone.parent as usize >= self.other.skeleton.bones.len() {
                return b;
            }
            b = bone.parent as usize;
        }
    }

    fn carry(&self, b: usize) -> Carry {
        let n = self.other.skeleton.bones[b].name.as_str();
        let from = self.from[b].pos();
        let to = Self::index(self.link, n).map_or(from, |i| self.to[i].pos());
        let (stem, side) = match (n.strip_suffix("_L"), n.strip_suffix("_R")) {
            (Some(s), _) => (s, "_L"),
            (_, Some(s)) => (s, "_R"),
            _ => (n, ""),
        };
        let (g, wide) = (self.size, self.wide);
        let along = |a: &str, b: &str, axis| self.length(&format!("{a}{side}"), &format!("{b}{side}"), axis);
        // Hands end between Link's size and their own.
        let hand = || (along("Wrist", "Finger_C_1", 0).min(g * 1.2) * wide).max(0.01).sqrt();
        // Legs that get much longer get thicker too, or they'd be sticks.
        let leg = along("Leg_1", "Leg_2", 1);
        let thick = wide * (leg / g).clamp(1., 2.6).sqrt();
        let sole = if from[1] > 0.01 { to[1] / from[1] } else { g };
        let scale = match stem {
            "Clavicle" | "Clavicle_Assist" => [along("Clavicle", "Arm_1", 0).min(wide), wide, wide],
            "Arm_1" | "Arm_1_Assist" => [along("Arm_1", "Arm_2", 0), wide, wide],
            "Arm_2" | "Elbow" | "Wrist_Assist" => {
                // Koroks have no hands.
                let long = self.ratio(&format!("Arm_2{side}"), &format!("Wrist{side}"), 0);
                [long.unwrap_or_else(|| along("Arm_2", "Weapon", 0)), wide, wide]
            }
            "Wrist" => [hand(); 3],
            _ if stem.starts_with("Finger") || stem.starts_with("Weapon") => [hand(); 3],
            "Leg_1" | "Knee" => [thick, leg, thick],
            "Leg_2" | "Ankle_Assist" => {
                let long = self.ratio(&format!("Leg_2{side}"), &format!("Ankle{side}"), 1);
                [thick, long.unwrap_or(sole), thick]
            }
            "Ankle" => [thick, sole, thick],
            "Toe" => [thick, sole.min(wide * 1.5), thick],
            "Spine_1" => [wide, self.length("Spine_1", "Spine_2", 1), wide],
            "Spine_2" => [wide, self.length("Spine_2", "Neck", 1), wide],
            "Neck" => [wide, self.length("Neck", "Head", 1), wide],
            "Waist" | "Skl_Root" | "Root" => [wide, self.length("Waist", "Leg_1_L", 1).clamp(g * 0.8, g * 1.25), wide],
            // The masks have to stay in front of the body.
            _ if self.size > 2. => [self.head, 0.74, wide * 1.25],
            _ => [self.head; 3],
        };
        Carry { from, to, scale }
    }

    /// For each of the other's bones, how to carry what it holds and which of Link's will hold it.
    fn bones(&self) -> Result<Vec<(Carry, u16)>> {
        let list = &self.other.skeleton.bones;
        let smooth = &self.link.skeleton.matrix_to_bone[..self.link.skeleton.smooth_count as usize];
        let head = Self::index(self.other, "Head").context("no head")?;
        let in_head = |mut b: usize| {
            for _ in 0..12 {
                if b == head {
                    return true;
                }
                b = list[b].parent as usize;
                if b >= list.len() {
                    break;
                }
            }
            false
        };
        let of_head = self.carry(head);
        Ok((0..list.len())
            .map(|b| {
                let a = self.known(b);
                let mut c = self.carry(a);
                let mut target = Self::index(self.link, &list[a].name).unwrap_or(0);
                if in_head(a) {
                    // The face moves around Link's own points: where the other's are far from them it would come
                    // apart, and stays still.
                    let far = len(sub(of_head.point(self.from[a].pos()), self.to[target].pos()));
                    c = of_head;
                    if far > 0.045 {
                        target = Self::index(self.link, "Head").unwrap_or(0);
                    }
                }
                if a != b {
                    // Fins, tails and plaits keep their shape, from where they grow.
                    let root = self.from[b].pos();
                    c = Carry { from: root, to: c.point(root), scale: [if in_head(a) { self.head } else { self.wide }; 3] };
                }
                while !smooth.contains(&(target as u16)) {
                    let up = self.link.skeleton.bones[target].parent as usize;
                    if up >= self.link.skeleton.bones.len() {
                        break;
                    }
                    target = up;
                }
                (c, target as u16)
            })
            .collect())
    }

    fn zone(&self, bone: u16) -> Zone {
        let n = self.link.skeleton.bones[bone as usize].name.as_str();
        let any = |l: &[&str]| l.iter().any(|s| n.starts_with(s));
        if any(&["Root", "Skl_Root", "Waist", "Leg", "Knee", "Ankle", "Toe"]) {
            Zone::Lower
        } else if any(&["Spine", "Clavicle", "Arm", "Elbow", "Wrist", "Finger", "Weapon"]) {
            Zone::Upper
        } else {
            Zone::Head
        }
    }
}

/// Who lends the champions and the king, who are ghosts, the look of the living.
const LIVING: [&str; 12] = [
    "Npc_Gerudo_Queen",
    "Npc_Gerudo_General",
    "Npc_Goron_HeroDescendants",
    "Npc_Zora_Prince",
    "Npc_Goron_Darnia",
    "Npc_Zora_Priest",
    "Npc_Rito_Hearts",
    "Npc_Gerudo_Champion",
    "Npc_Gerudo_Shopkeeper_000",
    "Npc_Shiekah_Heir",
    "Npc_Shiekah_Escort_000",
    "Npc_Hylia_Carpenter_001",
];

/// `ghost` as something solid, with the material of someone who is made of the same kinds of pictures. The game only
/// has each material's shader for the numbers of bones it uses it with, so that has to match too.
fn alive(living: &[Arc<Model>], ghost: &Material, shape: &VertexBuffer, bones: u8) -> Option<Material> {
    let sampler = |m: &Material, n: &str| m.samplers.iter().position(|s| s.0 == n).and_then(|i| m.textures.get(i)).cloned();
    let mut best: Option<(i32, &Material)> = None;
    for m in living {
        for (k, t) in m.materials.iter().enumerate() {
            let fits = t.samplers.iter().all(|s| sampler(ghost, &s.0).is_some())
                && t.shader_assign.attributes.iter().all(|a| shape.attributes.iter().any(|b| b.name == a.1))
                && m.shapes.iter().any(|s| s.material as usize == k && s.vertex_skin_count == bones);
            let score = t.samplers.len() as i32 * 10 + 5 * (t.name == ghost.name) as i32;
            if fits && best.as_ref().is_none_or(|b| b.0 < score) {
                best = Some((score, t));
            }
        }
    }
    let mut new = best?.1.clone();
    new.name = ghost.name.clone();
    for (i, s) in new.samplers.iter().enumerate() {
        if let Some(t) = sampler(ghost, &s.0) {
            new.textures[i] = t;
        }
    }
    Some(new)
}

/// `body` fitted to Link's skeleton. Both stand with their arms out, so moving and stretching each limb is enough.
pub fn fit(game: &Game, link: &Model, body: &Body) -> Result<Option<Fitted>> {
    let Some(name) = &body.model else { return Ok(None) };
    let file = game.parts(name)?;
    let images = game.images(name).unwrap_or_default();
    let known = KNOWN.iter().find(|n| n.id == *name);
    let m = file.models.iter().find(|m| m.name == *name).or(file.models.first()).context("an empty model")?;
    let pair = Pair::new(link, m, body.bulk)?;
    let bones = pair.bones()?;
    let smooth = &link.skeleton.matrix_to_bone[..link.skeleton.smooth_count as usize];

    // The materials with the player's colours.
    let mut defaults: Vec<V3> = vec![];
    let mut materials = m.materials.clone();
    let mut own: Vec<Shape> = m.shapes.clone();
    let ghostly = |m: &Material| m.textures.iter().any(|t| t == "Ghost_Lut_Fx" || t.starts_with("Npc_Zelda_"));
    if m.materials.iter().any(ghostly) {
        let living: Vec<Arc<Model>> = LIVING
            .iter()
            .filter_map(|n| game.parts(n).ok()?.models.iter().find(|m| m.name == *n).cloned().map(Arc::new))
            .collect();
        for s in own.iter_mut().filter(|s| ghostly(&m.materials[s.material as usize])) {
            let buffer = &m.vertex_buffers[s.vertex_buffer as usize];
            match alive(&living, &m.materials[s.material as usize], buffer, s.vertex_skin_count) {
                Some(new) => {
                    s.material = materials.iter().position(|m| *m == new).unwrap_or_else(|| {
                        materials.push(new);
                        materials.len() - 1
                    }) as u16;
                }
                None => log::warn!("{name}: nobody alive has what {} needs", s.name),
            }
        }
    }
    for mat in &mut materials {
        for c in used_colours(mat) {
            let Some(old) = param(mat, CONSTS[c]) else { continue };
            let base = match known.and_then(|n| n.paint.get(c.checked_sub(1)?)) {
                Some(p) => mul(face::linear(*p), 1. / SKIN_LIGHT),
                None if old == [1.; 3] => continue,
                None => old,
            };
            let slot = defaults.iter().position(|d| len(sub(*d, base)) < 0.02).unwrap_or_else(|| {
                defaults.push(base);
                defaults.len() - 1
            });
            let new = match body.colours.get(slot).copied().flatten() {
                Some(to) => mul(face::linear(to), 1. / SKIN_LIGHT),
                None => base,
            };
            set_param(mat, CONSTS[c], new);
        }
    }
    let seen: Vec<Option<Arc<Image>>> = materials
        .iter()
        .map(|mat| {
            let mut i = mix(mat, &images)?;
            if body.hue != 0. && !mat.name.contains("Eyeball") {
                hue(&mut i, body.hue);
            }
            Some(Arc::new(i))
        })
        .collect();

    let mut out = Fitted {
        shapes: vec![],
        materials: vec![],
        pictures: HashMap::new(),
        rigid: vec![],
        skin: [250, 190, 144],
        slots: defaults.iter().map(|d| face::shown(face::srgb(*d), SKIN_LIGHT)).collect(),
    };
    let (mut hands, mut hand_count) = ([0f32; 3], 0f32);
    let mut place: HashMap<(u16, usize), u16> = HashMap::new();
    for s in &own {
        let mat = &materials[s.material as usize];
        // A Goron's other shape is the ball.
        if mat.name.contains("Ball") || mat.textures.is_empty() {
            continue;
        }
        let t = mesh::read(m, s, &pair.from)?;
        // Koroks hold a branch where Link holds his weapon, and Sidon has a sword.
        let held: Vec<bool> = t
            .weights
            .iter()
            .map(|w| {
                let n = |b: usize| m.skeleton.bones[b].name.as_str();
                n(pair.known(w[0].0 as usize)).starts_with("Weapon") || n(w[0].0 as usize) == "Sword"
            })
            .collect();
        let count = s.vertex_skin_count as usize;
        let mut v = m.vertex_buffers[s.vertex_buffer as usize].clone();
        // Zelda's hair and dress hang from up to eight bones.
        let weights: Vec<Vec<(u16, f32)>> = match (mesh::attribute(&v, "_i1")?, mesh::attribute(&v, "_w1")?) {
            (Some(i), Some(w)) if count > 4 => {
                let more = |k: usize, j: usize| {
                    let b = m.skeleton.matrix_to_bone.get(i[k][j] as usize).copied().unwrap_or(0);
                    (b, if j < count - 4 { w[k][j] } else { 0. })
                };
                t.weights.iter().enumerate().map(|(k, four)| four.iter().copied().chain((0..4).map(|j| more(k, j))).collect()).collect()
            }
            _ => t.weights.iter().map(|w| w.to_vec()).collect(),
        };
        let (mut pos, mut nrm) = (vec![], vec![]);
        for i in 0..t.pos.len() {
            let (mut p, mut n, mut sum) = ([0.; 3], [0.; 3], 0f32);
            for (b, w) in weights[i].iter().filter(|w| w.1 > 0.) {
                let c = &bones[*b as usize].0;
                p = add(p, mul(c.point(t.pos[i]), *w));
                n = add(n, mul(std::array::from_fn(|k| t.nrm[i][k] / c.scale[k].max(1e-3)), *w));
                sum += w;
            }
            p = mul(p, 1. / sum.max(1e-6));
            n = norm(n);
            if count <= 1 {
                // With one bone, positions are around it.
                let back = pair.to[bones[t.weights[i][0].0 as usize].1 as usize].inverse();
                (p, n) = (back.point(p), norm(back.dir(n)));
            }
            pos.push([p[0], p[1], p[2], 1.]);
            nrm.push([n[0], n[1], n[2], 0.]);
        }
        mesh::set_attribute(&mut v, "_p0", &pos)?;
        mesh::set_attribute(&mut v, "_n0", &nrm)?;
        if count <= 1 {
            for name in ["_t0", "_b0"] {
                let Some(mut all) = mesh::attribute(&v, name)? else { continue };
                for (x, w) in all.iter_mut().zip(&t.weights) {
                    let b = w[0].0 as usize;
                    let d = pair.from[b].dir([x[0], x[1], x[2]]);
                    let d = norm(pair.to[bones[b].1 as usize].inverse().dir(d));
                    *x = [d[0], d[1], d[2], x[3]];
                }
                mesh::set_attribute(&mut v, name, &all)?;
            }
        }
        if count >= 1 {
            for (first, name) in [(0, "_i0"), (4, "_i1")].into_iter().filter(|x| x.0 < count) {
                let mut index = |w: &Vec<(u16, f32)>, k: usize| {
                    if k >= count.min(w.len()) {
                        return 0.;
                    }
                    let b = bones[w[k].0 as usize].1;
                    if count > 1 {
                        return smooth.iter().position(|x| *x == b).unwrap_or(0) as f32;
                    }
                    // `put` gives these their place in the list.
                    let at = out.rigid.iter().position(|x| *x == b).unwrap_or_else(|| {
                        out.rigid.push(b);
                        out.rigid.len() - 1
                    });
                    at as f32
                };
                let new: Vec<[f32; 4]> =
                    weights.iter().map(|w| std::array::from_fn(|k| index(w, first + k))).collect();
                mesh::set_attribute(&mut v, name, &new)?;
            }
        }
        // The bone that holds each vertex the most.
        let main: Vec<u16> = weights
            .iter()
            .map(|w| bones[w.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |w| w.0 as usize)].1)
            .collect();
        if let Some(i) = &seen[s.material as usize] {
            for (k, b) in main.iter().enumerate() {
                let n = &link.skeleton.bones[*b as usize].name;
                if n.starts_with("Finger") || n.starts_with("Wrist") {
                    let c = i.sample(t.uv[k][0], t.uv[k][1]);
                    hands = add(hands, [c[0], c[1], c[2]].map(|x| x.powf(2.2)));
                    hand_count += 1.;
                }
            }
        }
        let mut used: Vec<u16> = weights.iter().flatten().filter(|w| w.1 > 0.).map(|w| bones[w.0 as usize].1).collect();
        used.sort_unstable();
        used.dedup();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        pos.iter().for_each(|p| (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]))));
        let (mid, half) = (mul(add(lo, hi), 0.5), mul(sub(hi, lo), 0.5));
        let radius = pos.iter().map(|p| len([p[0], p[1], p[2]])).fold(0., f32::max);
        for (z, (kind, letter, groups)) in ZONES.iter().enumerate() {
            let of = |c: &[u32]| {
                // A triangle on the border of the clothes goes with what they hide.
                let z = [0, 1, 2].map(|k| pair.zone(main[c[k] as usize]));
                if z.iter().filter(|x| **x == Zone::Head).count() > 1 {
                    Zone::Head
                } else if z.contains(&Zone::Upper) {
                    Zone::Upper
                } else {
                    z.into_iter().find(|x| *x != Zone::Head).unwrap_or(Zone::Head)
                }
            };
            let idx: Vec<u32> = t.idx.chunks_exact(3).filter(|c| !held[c[0] as usize] && of(c) == *kind).flatten().copied().collect();
            if idx.is_empty() {
                continue;
            }
            let material = *place.entry((s.material, z)).or_insert_with(|| {
                let mut new = mat.clone();
                new.name = format!("{MARK}{letter}{}_{}", s.material, mat.name.trim_start_matches("Mt_"));
                if !groups.is_empty() && body.wears() {
                    let v = groups.iter().map(|g| g.to_string()).collect();
                    new.user_data = vec![UserData { name: "HideMaterialGroup".into(), value: UserValue::Str(v, false) }];
                }
                if let Some(i) = &seen[s.material as usize] {
                    out.pictures.insert(new.name.clone(), i.clone());
                }
                out.materials.push(new);
                out.materials.len() as u16 - 1
            });
            let mut part = s.clone();
            part.name = format!("{letter}_{}", s.name);
            part.material = material;
            part.bone = if count == 0 { bones[s.bone as usize].1 } else { 0 };
            part.skin_bones = if count == 0 { vec![part.bone] } else { used.clone() };
            part.meshes.truncate(1);
            let mesh = part.meshes.first_mut().context("no triangles")?;
            mesh.index_format = 2;
            mesh.index_count = idx.len() as u32;
            mesh.first_vertex = 0;
            mesh.sub_meshes = vec![(0, idx.len() as u32)];
            if t.pos.len() <= 0xffff {
                mesh.index_format = 1;
                mesh.indices = idx.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect();
            } else {
                mesh.indices = idx.iter().flat_map(|i| i.to_le_bytes()).collect();
            }
            part.bounding_boxes = [mid, half, mid, half].concat();
            part.radii = vec![radius];
            out.shapes.push((part, v.clone()));
        }
    }
    if hand_count > 0. {
        out.skin = face::shown(face::srgb(mul(hands, 1. / hand_count)), SKIN_LIGHT);
    }
    Ok(Some(out))
}

impl Fitted {
    /// The textures its materials need, out of the villager's.
    pub fn textures(&self, all: Vec<Texture>, turn: f32) -> Result<Vec<Texture>> {
        let wanted = |n: &String| self.materials.iter().any(|m| m.textures.contains(n));
        all.into_iter()
            .filter(|t| wanted(&t.name))
            .map(|mut t| {
                if turn == 0. || !t.name.contains("_Alb") || t.name.contains("Eyeball") {
                    return Ok(t);
                }
                let mut i = Image::from_texture(&t)?;
                hue(&mut i, turn);
                let user_data = std::mem::take(&mut t.user_data);
                Ok(Texture { user_data, ..i.to_texture(&t.name, t.format, t.channels) })
            })
            .collect()
    }
}

/// Draws nothing, but stays for the game to find.
fn empty(s: &mut Shape) {
    for m in &mut s.meshes {
        m.index_format = 1;
        m.index_count = 3;
        m.first_vertex = 0;
        m.sub_meshes = vec![(0, 3)];
        m.indices = vec![0; 6];
    }
}

/// Puts the villager in Link's model. His own body stays where it was, with nothing to draw.
pub fn put(link: &mut Model, f: &Fitted, armour: bool) -> Result<()> {
    for s in &mut link.shapes {
        if !armour || !link.materials[s.material as usize].name.starts_with("Mt_Belt") {
            empty(s);
        }
    }
    // Shapes held by one bone need it among the last ones of the list.
    let smooth = link.skeleton.smooth_count as usize;
    let mut place: Vec<f32> = vec![];
    for b in &f.rigid {
        let at = match link.skeleton.matrix_to_bone[smooth..].iter().position(|x| x == b) {
            Some(i) => i,
            None => {
                link.skeleton.matrix_to_bone.push(*b);
                link.skeleton.rigid_count += 1;
                link.skeleton.matrix_to_bone.len() - 1 - smooth
            }
        };
        place.push((smooth + at) as f32);
    }
    let first = link.materials.len() as u16;
    link.materials.extend(f.materials.iter().cloned());
    for (s, v) in &f.shapes {
        let (mut s, mut v) = (s.clone(), v.clone());
        if s.vertex_skin_count == 1 {
            let i: Vec<[f32; 4]> = mesh::attribute(&v, "_i0")?
                .context("no bones")?
                .iter()
                .map(|x| [place.get(x[0] as usize).copied().unwrap_or(0.), 0., 0., 0.])
                .collect();
            mesh::set_attribute(&mut v, "_i0", &i)?;
        }
        link.vertex_buffers.push(v);
        s.vertex_buffer = link.vertex_buffers.len() as u16 - 1;
        s.material += first;
        s.index = link.shapes.len() as u16;
        link.shapes.push(s);
    }
    link.total_vertices = link.vertex_buffers.iter().map(|v| v.vertex_count).sum();
    Ok(())
}

/// What a whole body changes in an armour: it wears its own clothes unless told otherwise, and no headgear fits it.
pub fn undress(m: &mut Model, body: &Body) -> bool {
    if body.model.is_none() {
        return false;
    }
    if body.wears() && !m.name.contains("_Head") && m.name != "Armor_Default_Lower" {
        return false;
    }
    m.shapes.iter_mut().for_each(empty);
    for u in m.user_data.iter_mut().filter(|u| u.name == "HideMaterialGroup") {
        u.value = UserValue::Str(vec![], false);
    }
    true
}

/// Paints a band of cloth around the chest on the skin's texture. `t` is the skin of the upper body.
pub fn band(img: &mut Image, t: &mesh::Tris, colour: Rgb) {
    let (w, h) = (img.w as f32, img.h as f32);
    let mut done = vec![false; img.px.len()];
    for c in t.idx.chunks_exact(3) {
        let i = [c[0] as usize, c[1] as usize, c[2] as usize];
        let p = i.map(|k| [t.uv[k][0] * w, t.uv[k][1] * h]);
        let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
        if area.abs() < 1e-6 || i.iter().all(|k| !(1.15..1.35).contains(&t.pos[*k][1]) || t.pos[*k][0].abs() > 0.25) {
            continue;
        }
        let range = |k: usize| {
            let lo = p.iter().map(|q| q[k]).fold(f32::MAX, f32::min).floor() as i64 - 1;
            lo..p.iter().map(|q| q[k]).fold(f32::MIN, f32::max).ceil() as i64 + 1
        };
        for y in range(1) {
            for x in range(0) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w1 = ((px - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (py - p[0][1])) / area;
                let w2 = ((p[1][0] - p[0][0]) * (py - p[0][1]) - (px - p[0][0]) * (p[1][1] - p[0][1])) / area;
                let k = [1. - w1 - w2, w1, w2];
                let o = y.rem_euclid(img.h as i64) as usize * img.w + x.rem_euclid(img.w as i64) as usize;
                if done[o] || k.iter().any(|k| *k < -0.06) {
                    continue;
                }
                let q: V3 = std::array::from_fn(|a| (0..3).map(|j| k[j] * t.pos[i[j]][a]).sum());
                let a = smooth(1.186, 1.189, q[1]) * (1. - smooth(1.297, 1.300, q[1])) * (1. - smooth(0.185, 0.19, q[0].abs()));
                if a > 0. {
                    // A hem, so that it reads as cloth.
                    let hem = (q[1] - 1.1975).abs() < 0.0015 || (q[1] - 1.2895).abs() < 0.0015;
                    let c = if hem { colour.map(|x| (x as f32 * 0.72) as u8) } else { colour };
                    img.blend(o, c, a);
                    done[o] = true;
                }
            }
        }
    }
}

fn bump(x: f32, at: f32, wide: f32) -> f32 {
    (-((x - at) / wide).powi(2)).exp()
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// The shape of the body, for Link, his clothes and every armour, with the arms out.
pub fn figure(f: &Figure, p: V3) -> V3 {
    let [mut x, mut y, mut z] = p;
    let side = if x < 0. { -1. } else { 1. };
    let a = x.abs();
    let trunk = 1. - smooth(0.16, 0.26, a) * smooth(1.18, 1.28, y);
    let waist = bump(y, 1.07, 0.10) * trunk;
    let hips = bump(y, 0.90, 0.13) * trunk;
    x *= 1. - 0.17 * f.waist * waist + 0.15 * f.hips * hips;
    z = 0.01 + (z - 0.01) * (1. - 0.11 * f.waist * waist + 0.14 * f.hips * hips);
    // The chest goes down a little more than up. Past 1 it gets wider too, or it'd end in points.
    let more = (f.bust - 1.).max(0.);
    let mid = 1.245 - 0.006 * more;
    let t = (y - mid) / if y > mid { 0.062 + 0.010 * more } else { 0.048 + 0.014 * more };
    let tall = (-t.abs().powf(2. + 0.8 * more)).exp();
    let lobes = (bump(a, 0.066 + 0.006 * more, 0.052 + 0.007 * more) + 0.25 * bump(a, 0., 0.05)) * tall;
    z += 0.052 * (f.bust - 0.2 * more) * lobes * smooth(0.0, 0.07, p[2]);
    // Arms and legs, around their bones.
    let arm = smooth(0.17, 0.26, a) * smooth(1.18, 1.26, y) * (1. - 0.6 * smooth(0.66, 0.74, a));
    let k = 1. + 0.20 * f.arms * arm;
    y = 1.359 + (y - 1.359) * k;
    z *= k;
    let leg = 1. - smooth(0.66, 0.86, y);
    let k = 1. + 0.20 * f.legs * leg * smooth(0.02, 0.16, y);
    x = side * (0.112 * leg + (x.abs() - 0.112 * leg) * k);
    z = 0.017 * leg + (z - 0.017 * leg) * k;
    // The neck goes with the arms, less and less up to where it meets the head, which keeps its shape: that edge goes
    // down from the nape to under the chin.
    let edge = (1.456 + 0.65 * (0.074 - p[2])).min(1.482);
    let neck = bump(y, 1.45, 0.045) * (1. - smooth(edge - 0.05, edge, y)) * (1. - smooth(0.07, 0.12, a));
    let k = 1. + 0.10 * f.arms * neck;
    [x * k, y, z * k]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character::look::Look;

    #[test]
    fn a_plain_figure_changes_nothing() {
        for p in [[0.1, 1.24, 0.12], [-0.6, 1.36, 0.], [0.11, 0.4, 0.03], [0., 0.9, -0.1]] {
            assert!(len(sub(figure(&Figure::default(), p), p)) < 1e-5);
        }
        // and one that isn't plain does the same to both sides
        let f = Figure { bust: 1., waist: 1., hips: 1., arms: -1., legs: 1. };
        let (a, b) = (figure(&f, [0.07, 1.24, 0.1]), figure(&f, [-0.07, 1.24, 0.1]));
        assert!((a[0] + b[0]).abs() < 1e-5 && a[2] == b[2] && a[2] > 0.1);
    }

    #[test]
    fn the_neck_stays_on_the_head() {
        // Where Link's neck meets his face and his head.
        let edge = [
            [0., 1.4561, 0.0740],
            [0.0158, 1.4600, 0.0703],
            [0.0333, 1.4658, 0.0596],
            [0.0456, 1.4717, 0.0516],
            [0.0577, 1.4824, 0.0432],
            [0.0646, 1.4893, 0.0401],
            [0.0646, 1.4932, 0.0113],
            [0.0501, 1.4912, -0.0161],
            [0.0303, 1.4863, -0.0399],
            [0., 1.4844, -0.0493],
        ];
        for (bust, waist, hips, arms, legs) in [(0., 0., 0., -1., 0.), (0., 0., 0., 1., 0.), (2., 1., 1., -1., 1.)] {
            let f = Figure { bust, waist, hips, arms, legs };
            for p in edge {
                assert!(len(sub(figure(&f, p), p)) < 1e-4, "{p:?} moved");
            }
            // and the neck below still follows the arms
            let low = [0.05, 1.41, 0.];
            assert!((figure(&f, low)[0] - low[0]) * arms > 0.001);
        }
    }

    #[test]
    fn races_change_what_they_should() {
        // Looks saved before there were races are Link's.
        let mut l = Look::from_json(r#"{"name":"x","hair":{"colour":[1,2,3]}}"#).unwrap();
        assert_eq!(l.body, Body::default());
        l.become_race(Race::Hylian, Kind::B);
        assert!(l.body.figure.bust > 0. && l.hair.colour == Some([1, 2, 3]));
        l.become_race(Race::Goron, Kind::A);
        assert!(l.body.figure == Figure::default() && l.hair.colour == Some([1, 2, 3]));
        l.body.model = Some("UMii_Goron_BodyC_M_000".into());
        // Someone who isn't in the list any more.
        let mut gone = l.clone();
        gone.body.model = Some("UMii_Goron_BodyC_B_000".into());
        assert_eq!(Look::from_json(&gone.to_json()).unwrap().body.model, Some("UMii_Goron_BodyC_M_000".into()));
        l.body.armour = true;
        assert!(!l.body.wears());
        assert_eq!(Look::from_json(&l.to_json()).unwrap(), l);
    }
}
