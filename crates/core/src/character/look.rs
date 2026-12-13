//! What the player chose. Saved as JSON beside the player's other settings.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum HairFrom {
    #[default]
    Link,
    None,
    /// A model of the game, by name.
    Game(String),
    /// An .obj, .gltf or .glb of the player's.
    File(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// Right, up and forward, in centimetres.
    pub offset: [f32; 3],
    pub size: f32,
    /// Width, height and depth over `size`.
    pub stretch: [f32; 3],
    /// Degrees around the right, up and forward axes.
    pub turn: [f32; 3],
}

impl Default for Place {
    fn default() -> Self {
        Self { offset: [0.; 3], size: 1., stretch: [1.; 3], turn: [0.; 3] }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hair {
    pub from: HairFrom,
    /// None keeps the colours the hair came with.
    pub colour: Option<Rgb>,
    pub texture: Option<PathBuf>,
    pub place: Place,
    /// 0 is stiff, 1 moves as much as Link's own.
    pub movement: f32,
    /// Draws the inside too: for imported hair made of sheets.
    pub two_sided: bool,
}

impl Default for Hair {
    fn default() -> Self {
        Self {
            from: HairFrom::Link,
            colour: None,
            texture: None,
            place: Place::default(),
            movement: 0.7,
            two_sided: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Eyes {
    pub left: Option<Rgb>,
    pub right: Option<Rgb>,
    pub white: Option<Rgb>,
    pub iris_size: f32,
    /// A picture of an iris, used instead of the game's.
    pub picture: Option<PathBuf>,
    pub lashes: Option<Rgb>,
}

impl Default for Eyes {
    fn default() -> Self {
        Self { left: None, right: None, white: None, iris_size: 1., picture: None, lashes: None }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum BrowFrom {
    #[default]
    Link,
    None,
    Game(u8),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brows {
    pub from: BrowFrom,
    /// None is the hair's colour.
    pub colour: Option<Rgb>,
    pub size: f32,
    pub thickness: f32,
    /// Outwards and up, in millimetres.
    pub offset: [f32; 2],
    pub tilt: f32,
}

impl Default for Brows {
    fn default() -> Self {
        Self { from: BrowFrom::Link, colour: None, size: 1., thickness: 1., offset: [0.; 2], tilt: 0. }
    }
}

/// Something laid on the skin: make-up, freckles, lines, stubble or a picture of the player's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Paint {
    /// A texture of the game's villagers, such as `Make_Alb.06`.
    pub game: Option<String>,
    pub file: Option<PathBuf>,
    pub colour: Option<Rgb>,
    pub strength: f32,
    /// Only for `file`: centimetres from the middle of the face, outwards and up, and the width.
    pub offset: [f32; 2],
    pub size: f32,
}

impl Default for Paint {
    fn default() -> Self {
        Self { game: None, file: None, colour: None, strength: 1., offset: [4., 0.], size: 4. }
    }
}

/// A beard, a moustache or glasses.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Extra {
    pub model: Option<String>,
    /// None is the hair's colour for beards, and the game's own for glasses.
    pub colour: Option<Rgb>,
    pub place: Place,
}

/// Every slider runs from -1 to 1, with 0 as Link's own face.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Shape {
    pub face_width: f32,
    pub face_length: f32,
    pub cheeks: f32,
    pub jaw: f32,
    pub chin_length: f32,
    pub chin_forward: f32,
    pub nose_length: f32,
    pub nose_width: f32,
    pub nose_height: f32,
    pub nose_bridge: f32,
    pub nose_tip: f32,
    pub eye_size: f32,
    pub eye_height: f32,
    pub eye_spacing: f32,
    pub eye_tilt: f32,
    pub brow_height: f32,
    pub mouth_width: f32,
    pub mouth_height: f32,
    pub lips: f32,
    pub ear_length: f32,
    pub ear_tilt: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Race {
    #[default]
    Hylian,
    Sheikah,
    Gerudo,
    Zora,
    Rito,
    Goron,
    Korok,
}

impl Race {
    pub const ALL: [Self; 7] =
        [Self::Hylian, Self::Sheikah, Self::Gerudo, Self::Zora, Self::Rito, Self::Goron, Self::Korok];
    /// Whether Link's own head and body, changed, can pass for one.
    pub fn human(self) -> bool {
        matches!(self, Self::Hylian | Self::Sheikah | Self::Gerudo)
    }
    /// The game has a single kind of Goron and of Korok.
    pub fn has_kinds(self) -> bool {
        !matches!(self, Self::Goron | Self::Korok)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    A,
    B,
}

/// The shape of a human body: every slider runs from -1 to 1, with 0 as Link's.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Figure {
    pub bust: f32,
    /// Narrower when higher.
    pub waist: f32,
    pub hips: f32,
    pub arms: f32,
    pub legs: f32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Body {
    pub race: Race,
    pub kind: Kind,
    /// Someone of the game's, whole. None is Link's body, which the other pages can change.
    pub model: Option<String>,
    /// With a whole body: shows the armour Link wears instead of the clothes it came with.
    pub armour: bool,
    /// In the order the model has them.
    pub colours: Vec<Option<Rgb>>,
    pub hue: f32,
    pub bulk: f32,
    pub figure: Figure,
    /// What covers a chest under the clothes.
    pub band: Option<Rgb>,
}

impl Body {
    /// Whether the armours are to be seen on it. Gorons and Koroks are too wide for any.
    pub fn wears(&self) -> bool {
        self.model.is_none() || self.armour && !matches!(self.race, Race::Goron | Race::Korok)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub name: String,
    pub body: Body,
    pub hair: Hair,
    pub skin: Option<Rgb>,
    pub eyes: Eyes,
    pub brows: Brows,
    pub lips: Option<Rgb>,
    pub paints: Vec<Paint>,
    pub shape: Shape,
    pub beard: Extra,
    pub moustache: Extra,
    pub glasses: Extra,
}

impl Look {
    pub fn from_json(s: &str) -> anyhow_ext::Result<Self> {
        let mut look: Self = serde_json::from_str(s)?;
        super::race::known(&mut look.body);
        Ok(look)
    }
    /// Changes the race: what makes one look like it is put on, and the rest of the look stays.
    pub fn become_race(&mut self, race: Race, kind: Kind) {
        let old = self.body.race;
        self.body = Body { race, kind, ..Default::default() };
        if !race.human() {
            return;
        }
        let b = kind == Kind::B;
        if b {
            self.body.figure = Figure { bust: 0.7, waist: 0.7, hips: 0.5, arms: -0.6, legs: -0.15 };
        }
        self.shape = match (race, b) {
            (Race::Gerudo, false) => Shape {
                nose_length: 0.7,
                nose_width: 0.3,
                nose_bridge: 0.5,
                jaw: 0.6,
                chin_length: 0.3,
                face_length: 0.3,
                eye_size: -0.35,
                eye_tilt: 0.3,
                ..Default::default()
            },
            (Race::Gerudo, true) => Shape {
                nose_length: 0.55,
                nose_bridge: 0.4,
                nose_width: -0.1,
                lips: 0.7,
                eye_size: 0.1,
                eye_tilt: 0.4,
                jaw: -0.2,
                cheeks: -0.2,
                ..Default::default()
            },
            (_, false) => Shape::default(),
            (_, true) => Shape {
                jaw: -0.45,
                chin_length: -0.2,
                cheeks: 0.1,
                nose_length: -0.2,
                nose_width: -0.35,
                lips: 0.45,
                eye_size: 0.3,
                brow_height: 0.2,
                face_width: -0.1,
                ..Default::default()
            },
        };
        self.brows.thickness = if b { 0.75 } else { 1. };
        // From one kind to the other the colours stay: they are the player's.
        if race != old {
            let (hair, eyes, skin) = match race {
                Race::Sheikah => (Some([232, 230, 226]), Some([150, 62, 46]), None),
                Race::Gerudo => (Some([196, 56, 30]), Some([92, 168, 78]), Some([176, 112, 70])),
                _ => (None, None, None),
            };
            self.hair.colour = hair;
            (self.eyes.left, self.eyes.right) = (eyes, eyes);
            self.skin = skin;
        }
        self.lips = match (race, b) {
            (Race::Gerudo, true) => Some([60, 130, 160]),
            (_, true) => Some([222, 130, 116]),
            _ => None,
        };
        let cut = |n: &str| HairFrom::Game(n.into());
        self.hair.from = match (race, b) {
            (Race::Hylian, false) => HairFrom::Link,
            (Race::Hylian, true) => cut("UMii_Hylia_Hair_C_004"),
            (Race::Sheikah, false) => cut("Npc_Shiekah_Escort_000"),
            (Race::Sheikah, true) => cut("Npc_Shiekah_Heir"),
            (_, false) => cut("UMii_Gerudo_Hair_C_001"),
            (_, true) => cut("UMii_Gerudo_Hair_C_000"),
        };
    }
    /// The same look with what its textures need: the colours a player picks are the ones the game shows.
    pub(super) fn stored(&self) -> Self {
        use super::face::{stored, EYE_LIGHT, HAIR_LIGHT, SKIN_LIGHT};
        let mut l = self.clone();
        let mut set = |c: &mut Option<Rgb>, light| *c = c.map(|c| stored(c, light));
        for c in [&mut l.hair.colour, &mut l.brows.colour, &mut l.beard.colour, &mut l.moustache.colour] {
            set(c, HAIR_LIGHT);
        }
        for c in [&mut l.eyes.left, &mut l.eyes.right, &mut l.eyes.white] {
            set(c, EYE_LIGHT);
        }
        for c in [&mut l.skin, &mut l.lips, &mut l.eyes.lashes, &mut l.glasses.colour, &mut l.body.band] {
            set(c, SKIN_LIGHT);
        }
        l.paints.iter_mut().for_each(|p| set(&mut p.colour, SKIN_LIGHT));
        l
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}
