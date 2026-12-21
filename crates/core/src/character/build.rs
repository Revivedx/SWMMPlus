//! Puts a look together: the same models and textures are drawn in the editor and written for the game.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex},
};

use anyhow_ext::{Context, Result};
use rayon::prelude::*;

use super::{
    face::{self, Face, LINK_HAIR, NPC_SCALE, Pictures},
    game::{Game, PACK, PACKED},
    hair::{self, Part},
    image::Image,
    look::{self, Extra, HairFrom, Look},
    math::*,
    mesh::{self, Tris},
    outfits::{self, Outfits},
    race, ray, view,
};
use crate::{
    bfres::{
        model::{File, Material, Model, Shape, UserValue, VertexBuffer},
        switch,
    },
    tex::{self, bntx::Texture},
};

pub type Pics = HashMap<String, Arc<Image>>;

pub struct Editor {
    pub game: Arc<Game>,
    link: File,
    bare_head: File,
    face: Face,
    /// The head's triangles in head space: what hair can't go under.
    skull: Tris,
    /// The same with the ears.
    ears: Tris,
    /// Link's own hair with nothing on his head.
    whole: Tris,
    /// Link's hair material and the vertices that go with it.
    hair_material: Material,
    hair_shape: Shape,
    hair_vertices: VertexBuffer,
    pictures: Mutex<Pictures>,
    hairs: Mutex<Vec<(String, Arc<Part>)>>,
    bodies: Mutex<Vec<(super::look::Body, Arc<race::Fitted>)>>,
}

/// What a look needs, worked out once for every piece of headgear.
pub struct Made {
    look: Look,
    hair: Option<Arc<Part>>,
    /// Textures that take the place of the game's, or are new.
    pub textures: Pics,
    extras: Vec<Piece>,
    /// Someone else's whole body.
    pub body: Option<Arc<race::Fitted>>,
    hair_colour: super::look::Rgb,
}

struct Piece {
    /// In head space.
    tris: Tris,
    material: Material,
    /// The shape and vertices it copies, for pieces that keep their own material.
    like: Option<(Shape, VertexBuffer)>,
    name: String,
}

fn hides(m: &Model, group: &str) -> bool {
    m.user_data.iter().any(|u| {
        u.name == "HideMaterialGroup" && matches!(&u.value, UserValue::Str(v, _) if v.iter().any(|g| g == group))
    })
}

fn texture<'a>(m: &'a Material, sampler: &str) -> Option<&'a str> {
    let i = m.samplers.iter().position(|s| s.0 == sampler)?;
    m.textures.get(i).map(String::as_str)
}

fn hair_textured(m: &Material) -> bool {
    texture(m, "_a0").is_some_and(|t| t.contains("_Hair_"))
}

/// Disguises whose hair is part of the costume: it takes the colour, not the cut.
fn keeps_hair(m: &Model) -> bool {
    ["Armor_174_", "Armor_176_", "Armor_220_"].iter().any(|n| m.name.starts_with(n))
}

fn is_head(m: &Model) -> bool {
    m.name.contains("_Head") && !hides(m, "G_Head_All")
}

impl Editor {
    pub fn open(romfs: &crate::game_dir::GameDir) -> Result<Self> {
        let game = Arc::new(Game::open(romfs)?);
        let link = game.model("Link")?;
        let bare_head = game.model("Armor_Default")?;
        let m = link.models.first().context("Link's model is empty")?;
        let rest = mesh::rest(&m.skeleton);
        let (mut shapes, mut skull) = (Vec::new(), Tris::default());
        for s in &m.shapes {
            let name = m.materials[s.material as usize].name.as_str();
            if name == "Mt_Face" || name == "Mt_Head" {
                let mut t = mesh::read(m, s, &rest)?;
                hair::to_head(&mut t);
                skull.append(&t);
                shapes.push((t, name == "Mt_Head"));
            }
        }
        let ears = skull.clone();
        // The ears would hold hair out.
        skull.retain(|t, i| i.iter().all(|k| t.pos[*k as usize][0].abs() < 0.1));
        let images = game.images("Link")?;
        let face = face::prepare(&game, &shapes, images.get("Link_Head_Alb").context("no face texture")?)?;
        let head = bare_head.models.iter().find(|m| m.name.contains("_Head")).context("no hair model")?;
        let (mut whole, rest) = (Tris::default(), mesh::rest(&head.skeleton));
        for s in head.shapes.iter().filter(|s| hair_textured(&head.materials[s.material as usize])) {
            whole.append(&mesh::read(head, s, &rest)?);
        }
        hair::to_head(&mut whole);
        let shape = head
            .shapes
            .iter()
            .filter(|s| head.materials[s.material as usize].name == "Mt_Hair")
            .max_by_key(|s| s.vertex_skin_count)
            .context("Link's hair isn't where it should be")?;
        let (hair_material, hair_shape) = (head.materials[shape.material as usize].clone(), shape.clone());
        let hair_vertices = head.vertex_buffers[shape.vertex_buffer as usize].clone();
        Ok(Self {
            game,
            link,
            face,
            skull,
            ears,
            whole,
            hair_material,
            hair_shape,
            hair_vertices,
            bare_head,
            pictures: Default::default(),
            hairs: Default::default(),
            bodies: Default::default(),
        })
    }

    /// Link's head without hair, in the place hair models are made around.
    pub fn head(&self) -> &Tris {
        &self.ears
    }

    /// Link's own skin colour, for the picker to start from.
    pub fn skin(&self) -> super::look::Rgb {
        face::shown(self.face.skin, face::SKIN_LIGHT)
    }

    fn hair(&self, look: &Look) -> Result<Option<Arc<Part>>> {
        // The place and the colour don't change the mesh that was read.
        let h = &look.hair;
        let key = format!("{:?} {:?} {}", h.from, h.texture, h.two_sided);
        if let Ok(l) = self.hairs.lock()
            && let Some((_, p)) = l.iter().find(|x| x.0 == key)
        {
            return Ok(Some(p.clone()));
        }
        let mut files = self.pictures.lock().unwrap_or_else(|e| e.into_inner());
        let Some(p) = hair::load(&self.game, h, &mut files)? else { return Ok(None) };
        let p = Arc::new(p);
        if let Ok(mut l) = self.hairs.lock() {
            l.push((key, p.clone()));
            if l.len() > 12 {
                l.remove(0);
            }
        }
        Ok(Some(p))
    }

    /// The whole body of a look, if it isn't Link's.
    pub fn fitted(&self, body: &super::look::Body) -> Result<Option<Arc<race::Fitted>>> {
        if let Ok(l) = self.bodies.lock()
            && let Some((_, f)) = l.iter().find(|x| x.0 == *body)
        {
            return Ok(Some(f.clone()));
        }
        let Some(f) = race::fit(&self.game, &self.link.models[0], body)? else { return Ok(None) };
        let f = Arc::new(f);
        if let Ok(mut l) = self.bodies.lock() {
            l.push((body.clone(), f.clone()));
            if l.len() > 8 {
                l.remove(0);
            }
        }
        Ok(Some(f))
    }

    /// With someone else's body, only the skin the armours show is Link's.
    fn make_body(&self, look: &Look, body: Arc<race::Fitted>) -> Result<Made> {
        let mut textures = Pics::new();
        if look.body.wears() {
            let own = self.game.images("Link")?;
            let mut i = (**own.get("Link_Skin_Alb").context("Link has no skin")?).clone();
            face::tint_skin(&mut i, self.face.skin, face::stored(body.skin, face::SKIN_LIGHT), |_| false);
            textures.insert("Link_Skin_Alb".into(), Arc::new(i));
        }
        let look = Look { body: look.body.clone(), ..Default::default() };
        Ok(Made { look, hair: None, textures, extras: vec![], body: Some(body), hair_colour: LINK_HAIR })
    }

    pub fn make(&self, look: &Look) -> Result<Made> {
        let look = &look.stored();
        if let Some(b) = self.fitted(&look.body)? {
            return self.make_body(look, b);
        }
        let part = self.hair(look)?;
        let hair_colour = hair::main_colour(part.as_deref(), &look.hair);
        let own = self.game.images("Link")?;
        let mut out: Pics = HashMap::new();
        let mut put = |n: &str, i: Image| out.insert(n.to_string(), Arc::new(i));
        let mut files = self.pictures.lock().unwrap_or_else(|e| e.into_inner());
        let find = |n: &str| own.get(n).with_context(|| format!("Link has no {n}"));

        let plain = Look { hair: look.hair.clone(), skin: look.skin, lips: look.lips, paints: look.paints.clone(),
                           brows: look.brows.clone(), ..Default::default() };
        if plain != Look::default() {
            put("Link_Head_Alb", face::paint(&self.game, &self.face, look, &mut files, hair_colour)?);
        }
        let bald = look.hair.from == HairFrom::None;
        let chest = look.body.figure.bust > 0.05;
        if look.skin.is_some() || bald || hair_colour != LINK_HAIR || chest {
            let mut i = (**find("Link_Skin_Alb")?).clone();
            if bald || hair_colour != LINK_HAIR {
                face::nape(&mut i, (!bald).then_some(hair_colour), self.face.skin);
            }
            if let Some(to) = look.skin {
                face::tint_skin(&mut i, self.face.skin, to, |_| false);
            }
            if chest {
                let m = &self.link.models[0];
                let of = |s: &&Shape| m.materials[s.material as usize].name == "Mt_Upper_Skin";
                let cloth = look.body.band.unwrap_or_else(|| face::stored(race::BAND, face::SKIN_LIGHT));
                for s in m.shapes.iter().filter(of) {
                    race::band(&mut i, &mesh::read(m, s, &mesh::rest(&m.skeleton))?, cloth);
                }
            }
            put("Link_Skin_Alb", i);
        }
        for (n, to) in [("Link_Eyeball_L_Alb", look.eyes.left), ("Link_Eyeball_R_Alb", look.eyes.right)] {
            let i = find(n)?;
            let new = face::eye(i, look, to, &mut files)?;
            if new != **i {
                put(n, new);
            }
        }
        if let Some(c) = look.eyes.lashes {
            let mut i = (**find("Link_Eyelashes_Alb")?).clone();
            i.px.iter_mut().for_each(|p| *p = [c[0], c[1], c[2], p[3]]);
            put("Link_Eyelashes_Alb", i);
        }
        match &part {
            Some(p) => {
                let [c, n, s] = hair::pictures(p, &look.hair);
                put("Link_Hair_Alb", c);
                put("Link_Hair_Nrm", n);
                put("Link_Hair_Spm", s);
            }
            None => {
                if let Some(to) = look.hair.colour {
                    put("Link_Hair_Alb", recolour_hair(find("Link_Hair_Alb")?, to));
                }
            }
        }
        drop(files);

        let mut extras = Vec::new();
        let mut add_hairy = |e: &Extra, id: &str, pivot: V3| -> Result<()> {
            let Some(model) = &e.model else { return Ok(()) };
            let (mut t, textures) = self.extra(model, "")?;
            // These hang from a point of the villagers' face: bring them to the same place of Link's.
            t.pos.iter_mut().for_each(|p| *p = add(mul(*p, NPC_SCALE), pivot));
            t.pos.iter_mut().for_each(|p| *p = face::morph(&look.shape, *p));
            hair::place(&mut t, &e.place, pivot);
            let mut material = self.hair_material.clone();
            material.name = format!("Mt_{id}");
            let part = Part { tris: Tris::default(), colour: None, normal: textures.0, shine: textures.1, shade: None };
            let colour = super::look::Hair { colour: Some(e.colour.unwrap_or(hair_colour)), ..Default::default() };
            let [c, n, s] = hair::pictures(&part, &colour);
            for (sampler, kind, i) in [("_a0", "Alb", c), ("_n0", "Nrm", n), ("_s0", "Spm", s)] {
                let name = format!("Link_{id}_{kind}");
                if let Some(k) = material.samplers.iter().position(|x| x.0 == sampler) {
                    material.textures[k] = name.clone();
                }
                out.insert(name, Arc::new(i));
            }
            extras.push(Piece { tris: t, material, like: None, name: id.into() });
            Ok(())
        };
        // Beards are modelled around the head instead; Link's chin is shorter.
        add_hairy(&look.beard, "Beard", [0., 0.020, 0.])?;
        add_hairy(&look.moustache, "Moustache", self.front(0.004, 0.002))?;
        if let Some(model) = &look.glasses.model {
            let file = self.game.parts(model)?;
            let images = self.game.images(model)?;
            let m = file.models.first().context("those glasses are empty")?;
            let rest = mesh::rest(&m.skeleton);
            for s in &m.shapes {
                let mut t = mesh::read(m, s, &rest)?;
                t.pos.iter_mut().for_each(|p| *p = mul(*p, NPC_SCALE));
                hair::place(&mut t, &look.glasses.place, [0., 0.07, 0.1]);
                let mut material = m.materials[s.material as usize].clone();
                for n in &mut material.textures {
                    let Some(i) = images.get(n) else { continue };
                    let mut i = (**i).clone();
                    // The game colours the frames, which are white in the picture.
                    let to = look.glasses.colour.unwrap_or([52, 34, 22]);
                    if n.contains("Frame") && n.ends_with("_Alb") {
                        i.px.iter_mut().for_each(|p| *p = [to[0], to[1], to[2], p[3]]);
                    }
                    let name = format!("Link_{}", n.trim_start_matches("UMii_Hylia_"));
                    out.insert(name.clone(), Arc::new(i));
                    *n = name;
                }
                material.name = material.name.replace("Mt_", "Mt_Link_");
                let like = (s.clone(), m.vertex_buffers[s.vertex_buffer as usize].clone());
                extras.push(Piece { tris: t, name: format!("Glasses_{}", extras.len()), material, like: Some(like) });
            }
        }
        Ok(Made { look: look.clone(), hair: part, textures: out, extras, body: None, hair_colour })
    }

    /// The skin in front of the head at a height, a little forward.
    fn front(&self, y: f32, out: f32) -> V3 {
        let z = ray::nearest(&self.skull, [0.0005, y, 0.5], [0., 0., -1.]).map_or(0.13, |h| 0.5 - h.t);
        [0., y, z + out]
    }

    #[allow(clippy::type_complexity)]
    fn extra(&self, name: &str, _: &str) -> Result<(Tris, (Option<Arc<Image>>, Option<Arc<Image>>))> {
        let file = self.game.parts(name)?;
        let images = self.game.images(name)?;
        let m = file.models.first().context("that model is empty")?;
        let rest = mesh::rest(&m.skeleton);
        let mut t = Tris::default();
        for s in &m.shapes {
            t.append(&mesh::read(m, s, &rest)?);
        }
        let mat = m.materials.first().context("that model has no material")?;
        let get = |n: &str| texture(mat, n).and_then(|n| images.get(n).cloned());
        Ok((t, (get("_n0"), get("_s0"))))
    }

    /// Link himself, with his face moved.
    pub fn body(&self, made: &Made) -> Result<File> {
        let mut file = self.link.clone();
        let s = made.look.shape;
        let m = &mut file.models[0];
        if let Some(b) = &made.body {
            race::put(m, b, made.look.body.wears())?;
            return Ok(file);
        }
        let figure = made.look.body.figure;
        let rest = mesh::rest(&m.skeleton);
        let of_head = ["Mt_Face", "Mt_Head", "Mt_Eyelashes", "Mt_Eyeball_L", "Mt_Eyeball_R", "Mt_Earring"];
        for k in 0..m.shapes.len() {
            let name = m.materials[m.shapes[k].material as usize].name.clone();
            let head = of_head.contains(&name.as_str());
            let face = |p: V3| on_head(&s, p);
            if head && s != Default::default() {
                if name == "Mt_Earring" {
                    // Follows the ear without changing shape.
                    let t = mesh::read(m, &m.shapes[k], &rest)?;
                    let d: [V3; 2] = [-1f32, 1.].map(|side| {
                        let of = |p: &&V3| p[0] * side > 0.;
                        let (sum, n) = t.pos.iter().filter(of).fold(([0.; 3], 0f32), |(s, n), p| (add(s, *p), n + 1.));
                        let mid = mul(sum, 1. / n.max(1.));
                        sub(face(mid), mid)
                    });
                    deform(m, k, &rest, &|p| add(p, d[(p[0] > 0.) as usize]))?;
                } else {
                    deform(m, k, &rest, &face)?;
                }
            } else if !head {
                reshape(m, k, &rest, &figure, &s)?;
            }
        }
        Ok(file)
    }

    /// What the body changes in an armour. One that isn't Link's `cut` already has the figure its author gave it.
    /// False when there was nothing to change.
    fn shape_armour(&self, file: &mut File, made: &Made, cut: bool) -> Result<bool> {
        let body = &made.look.body;
        let figure = if cut { body.figure } else { Default::default() };
        let mut changed = false;
        for m in &mut file.models {
            changed |= race::undress(m, body);
            let clothes = m.name.contains("_Upper") || m.name.contains("_Lower");
            if clothes && body.model.is_none() {
                let rest = mesh::rest(&m.skeleton);
                for k in 0..m.shapes.len() {
                    changed |= reshape(m, k, &rest, &figure, &made.look.shape)?;
                }
            }
        }
        Ok(changed)
    }

    /// Gives the headgear of an armour the look's hair, beard and glasses. False when there was nothing to change.
    pub fn dress(&self, file: &mut File, made: &Made) -> Result<bool> {
        let mut changed = false;
        for m in file.models.iter_mut().filter(|m| is_head(m)) {
            changed |= self.dress_head(m, made).with_context(|| format!("{} can't be changed", m.name))?;
        }
        Ok(changed)
    }

    fn dress_head(&self, m: &mut Model, made: &Made) -> Result<bool> {
        let look = &made.look;
        let rest = mesh::rest(&m.skeleton);
        let Some(head) = m.skeleton.bones.iter().position(|b| b.name == "Head") else { return Ok(false) };
        let smooth: Vec<bool> = {
            let s = &m.skeleton;
            let list = &s.matrix_to_bone[..s.smooth_count as usize];
            (0..s.bones.len()).map(|b| list.contains(&(b as u16))).collect()
        };
        let (mut old, mut hat) = (Tris::default(), Tris::default());
        let mut like = None;
        for s in &m.shapes {
            let mut t = mesh::read(m, s, &rest)?;
            hair::to_head(&mut t);
            if hair_textured(&m.materials[s.material as usize]) {
                old.append(&t);
                like.get_or_insert(s.material);
            } else {
                hat.append(&t);
            }
        }
        let mut changed = false;
        let new_hair = made.hair.is_some() || look.hair.from == HairFrom::None;
        if let (Some(material), true) = (like, new_hair && !keeps_hair(m)) {
            let name = m.materials[material as usize].name.clone();
            let hair_materials: Vec<bool> = m.materials.iter().map(hair_textured).collect();
            mesh::retain_shapes(m, |s| !hair_materials[s.material as usize]);
            m.materials[material as usize] = Material { name, ..self.hair_material.clone() };
            let mut t = match &made.hair {
                Some(p) => {
                    let mut t = p.tris.clone();
                    hair::place(&mut t, &look.hair.place, [0., 0.08, 0.]);
                    let cut = hair::trim(&t, &self.whole, &old);
                    hair::tuck(&mut t, &hat, &self.skull, -0.07, &cut);
                    if t.idx.is_empty() { speck() } else { t }
                }
                // The game expects the shape: a speck inside the head.
                None => speck(),
            };
            let (head, smooth) = movable(head, &smooth, m)?;
            let bone = |n: &str| {
                let b = m.skeleton.bones.iter().position(|b| b.name == n)?;
                smooth[b].then_some(b as u16)
            };
            let hang = hair::Hang { neck: bone("Neck"), tail: bone("Ponytail_A_1") };
            hair::follow(&mut t, &old, head, hang, &smooth, if made.hair.is_some() { look.hair.movement } else { 0. });
            self.add_hairy(m, t, material, "Hair_1")?;
            changed = true;
        }
        if !made.extras.is_empty() && !hides(m, "G_Face_Only") {
            for e in &made.extras {
                let mut t = e.tris.clone();
                m.materials.push(e.material.clone());
                let material = m.materials.len() as u16 - 1;
                match &e.like {
                    None => {
                        let Ok((head, _)) = movable(head, &smooth, m) else {
                            m.materials.pop();
                            continue;
                        };
                        hair::tuck(&mut t, &hat, &self.skull, -1., &[]);
                        t.weights = vec![[(head, 1.), (head, 0.), (head, 0.), (head, 0.)]; t.pos.len()];
                        self.add_hairy(m, t, material, &e.name)?;
                    }
                    Some((shape, vertices)) => {
                        // Held by one bone, as the villagers wear them: around that bone, with no weights.
                        hair::from_head(&mut t);
                        t.transform(&rest[head].inverse());
                        let shape = Shape { material, bone: head as u16, ..shape.clone() };
                        let s = mesh::write(m, &shape, vertices, &format!("{}__{}", e.name, e.material.name), &t, false)?;
                        push(m, s);
                    }
                }
                changed = true;
            }
        }
        if changed {
            m.total_vertices = m.vertex_buffers.iter().map(|v| v.vertex_count).sum();
        }
        Ok(changed)
    }

    fn add_hairy(&self, m: &mut Model, mut t: Tris, material: u16, name: &str) -> Result<()> {
        hair::from_head(&mut t);
        let like = Shape { material, bone: 0, ..self.hair_shape.clone() };
        let name = format!("{name}__{}", m.materials[material as usize].name);
        let s = mesh::write(m, &like, &self.hair_vertices, &name, &t, true)?;
        push(m, s);
        Ok(())
    }

    /// Some headgear brings its own copy of the hair's colours, which needs the new ones too.
    fn own_hair(&self, armour: &str, file: &File, made: &Made, outfits: &Outfits) -> Pics {
        let look = &made.look;
        let replaced = made.hair.is_some() || look.hair.from == HairFrom::None;
        if !replaced && look.hair.colour.is_none() {
            return Pics::new();
        }
        let theirs = match outfits.textures(armour) {
            Some(Ok(all)) => Some(all),
            Some(Err(e)) => {
                log::warn!("{armour} keeps its hair's colour: {e:#}");
                return Pics::new();
            }
            None => None,
        };
        let images = match &theirs {
            Some(_) => Default::default(),
            None => match self.game.images(armour) {
                Ok(i) => i,
                Err(_) => return Pics::new(),
            },
        };
        let image = |n: &str| match &theirs {
            Some(all) => Image::from_texture(all.iter().find(|t| t.name == n)?).ok().map(Arc::new),
            None => images.get(n).cloned(),
        };
        let models = file.models.iter().filter(|m| is_head(m) && (!replaced || keeps_hair(m)));
        models
            .flat_map(|m| &m.materials)
            .filter(|m| hair_textured(m))
            .filter_map(|m| texture(m, "_a0"))
            .filter_map(|t| Some((t.to_string(), Arc::new(recolour_hair(&*image(t)?, made.hair_colour)))))
            .collect()
    }

    /// What the editor draws: Link and the headgear of `armour`, or his bare head.
    pub fn preview(&self, look: &Look, armour: Option<&str>) -> Result<Vec<view::Part>> {
        let made = self.make(look)?;
        let body = self.body(&made)?;
        let mut head = match armour {
            Some(a) => {
                let mut set = self.game.model(a)?;
                if !set.models.iter().any(|m| m.name.contains("_Head")) {
                    set.models.extend(self.bare_head.models.iter().filter(|m| m.name.contains("_Head")).cloned());
                }
                set
            }
            None => self.bare_head.clone(),
        };
        if made.body.is_none() {
            self.dress(&mut head, &made)?;
        }
        self.shape_armour(&mut head, &made, true)?;
        let dyed = armour.map(|a| self.own_hair(a, &head, &made, &Outfits::default())).unwrap_or_default();
        let own = self.game.images("Link")?;
        let theirs = armour.map(|a| self.game.images(a)).transpose()?.unwrap_or_default();
        // The headgear, and the rest of the set when the same file has it.
        let first = |part: &str| head.models.iter().find(|m| m.name.contains(part));
        let worn: Vec<&Model> = if armour.is_some() {
            ["_Head", "_Upper", "_Lower"].iter().filter_map(|p| first(p)).collect()
        } else {
            first("_Head").into_iter().collect()
        };
        // Each of Link's materials names the groups that hide it.
        let hidden = |m: &Material| {
            m.user_data.iter().any(|u| {
                u.name == "HideMaterialGroup"
                    && matches!(&u.value, UserValue::Str(v, _) if worn.iter().any(|w| v.iter().any(|g| hides(w, g))))
            })
        };
        let mut parts = Vec::new();
        if made.body.is_none() && !worn.iter().any(|w| hides(w, "G_Head_All")) {
            // The lips stand a little apart until the game moves them: something dark behind.
            let at = face::morph(&look.shape, self.front(face::MOUTH[1], -0.006));
            let (w, h) = (0.034 * (1. + 0.45 * look.shape.mouth_width), 0.006);
            let mut tris = Tris {
                pos: vec![[-w, -h, -0.016], [0., -h, 0.], [w, -h, -0.016], [-w, h, -0.016], [0., h, 0.], [w, h, -0.016]],
                nrm: vec![[0., 0., 1.]; 6],
                uv: vec![[0.; 2]; 6],
                weights: vec![[(0, 0.); 4]; 6],
                idx: vec![0, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4],
            };
            tris.pos.iter_mut().for_each(|p| *p = add(*p, at));
            hair::from_head(&mut tris);
            let tint = face::linear([52, 26, 24]);
            parts.push(view::Part { tris: Arc::new(tris), tint, texture: None, cut: 0., shine: 0., light: 1.5 });
        }
        for (m, link) in body.models.iter().map(|m| (m, true)).chain(worn.iter().map(|m| (*m, false))) {
            let rest = mesh::rest(&m.skeleton);
            for s in &m.shapes {
                let mat = &m.materials[s.material as usize];
                if link && hidden(mat) || mat.name == "Mt_Link_Glass" {
                    continue;
                }
                let name = texture(mat, "_a0").unwrap_or("");
                let mixed = made.body.as_ref().and_then(|b| b.pictures.get(&mat.name)).cloned();
                let t = [&made.textures, &dyed, &*own, &*theirs].iter().find_map(|p| p.get(name)).cloned();
                let t = mixed.or(t);
                parts.push(view::Part {
                    tris: Arc::new(mesh::read(m, s, &rest)?),
                    tint: if t.is_some() { [1.; 3] } else { face::linear([150, 150, 160]) },
                    texture: t,
                    cut: if mat.name == "Mt_Eyelashes" { 0.5 } else { 0. },
                    light: if mat.name.contains("Eyeball") {
                        face::EYE_LIGHT
                    } else if hair_textured(mat) || mat.name.contains("Hair") {
                        face::HAIR_LIGHT
                    } else {
                        face::SKIN_LIGHT
                    },
                    shine: if mat.name.contains("Eyeball") { 0.06 } else if mat.name.contains("Hair") { 0.06 } else { 0.03 },
                });
            }
        }
        Ok(parts)
    }

    /// Every file the look changes, by its path in the game, as the game keeps them. Those inside a pack are named
    /// `<pack>//<path>`. The clothes are the ones of `outfits`, where it has them.
    pub fn export(&self, look: &Look, outfits: &Outfits) -> Result<BTreeMap<String, Vec<u8>>> {
        let made = self.make(look)?;
        let mut out = BTreeMap::new();
        let pack = |raw: &[u8]| roead::yaz0::compress(raw);
        let body = self.body(&made)?;
        let textured = !made.textures.is_empty() || made.body.is_some();
        // Link's model and his textures go together: never one of them with a mod's other.
        if body != self.link || textured && outfits.has("Link") {
            out.insert(format!("{PACK}//Model/Link.sbfres"), pack(&switch::write(&body)?));
        }
        if textured || body != self.link && outfits.has("Link.Tex") {
            let mut all = replace_textures(self.game.textures("Link")?, &made.textures, true);
            if let (Some(b), Some(name)) = (&made.body, &made.look.body.model) {
                all.extend(b.textures(self.game.textures(name)?, made.look.body.hue)?);
            }
            out.insert(format!("{PACK}//Model/Link.Tex.sbfres"), pack(&tex_file("Link", &all)?));
        }
        let mut names = self.game.armours();
        names.push(PACKED[1].into());
        let new_hair = made.body.is_none() && (made.hair.is_some() || made.look.hair.from == HairFrom::None);
        let files: Vec<Vec<(String, Vec<u8>)>> = names
            .par_iter()
            .map(|n| {
                let place = |f: &str| {
                    let p = format!("Model/{f}.sbfres");
                    if PACKED.contains(&n.as_str()) { format!("{PACK}//{p}") } else { p }
                };
                let mut files = vec![];
                // An armour with animations this doesn't read can't be written again: it keeps Link's own hair.
                let mut file = match outfits.model(n).unwrap_or_else(|| self.game.model(n)) {
                    Ok(f) => f,
                    Err(e) => {
                        log::warn!("{n} stays as it is: {e:#}");
                        return Ok(files);
                    }
                };
                let modded = outfits.has(n);
                let cut = !modded || self.game.model(n).is_ok_and(|own| outfits::same_cut(&own, &file));
                let change = |file: &mut File| -> Result<(bool, bool)> {
                    let shaped = self.shape_armour(file, &made, cut)?;
                    Ok((made.body.is_none() && self.dress(file, &made)?, shaped))
                };
                let (mut dressed, mut shaped) = match change(&mut file) {
                    Ok(c) => c,
                    // (what a mod's author did with a model can be anything)
                    Err(e) if modded => {
                        log::warn!("{n} stays as the mod has it: {e:#}");
                        return Ok(files);
                    }
                    Err(e) => return Err(e),
                };
                if modded && !dressed && n == PACKED[1] && new_hair {
                    // The bare head is the character's: with a mod's hair nothing here knows, Link's is the base.
                    file = self.game.model(n)?;
                    shaped = self.shape_armour(&mut file, &made, true)?;
                    dressed = self.dress(&mut file, &made)?;
                }
                if dressed || shaped {
                    files.push((place(n), pack(&switch::write(&file)?)));
                }
                let new = if made.body.is_none() { self.own_hair(n, &file, &made, outfits) } else { Pics::new() };
                if !new.is_empty() {
                    let all = match outfits.textures(n) {
                        Some(t) => t?,
                        None => self.game.textures(n)?,
                    };
                    let all = replace_textures(all, &new, false);
                    files.push((place(&format!("{n}.Tex")), pack(&tex_file(n, &all)?)));
                }
                Ok(files)
            })
            .collect::<Result<_>>()?;
        out.extend(files.into_iter().flatten());
        Ok(out)
    }
}

/// A point of Link's head, or of the neck under it, moved by the face's sliders.
fn on_head(s: &look::Shape, p: V3) -> V3 {
    add(face::morph(s, sub(p, face::HEAD)), face::HEAD)
}

/// Gives a piece of the body or of the clothes the body's figure. The neck's skin also follows the face, which it
/// meets under the jaw: a gap shows there otherwise. False when there was nothing to change.
fn reshape(m: &mut Model, shape: usize, rest: &[M34], figure: &look::Figure, shape_of_face: &look::Shape) -> Result<bool> {
    let neck = m.materials[m.shapes[shape].material as usize].name == "Mt_Upper_Skin" && *shape_of_face != Default::default();
    if !neck && *figure == Default::default() {
        return Ok(false);
    }
    deform(m, shape, rest, &|p| {
        let p = race::figure(figure, p);
        // (only the neck: the arms and the chest are lower or further to the side)
        if neck && p[1] > 1.40 && p[0].abs() < 0.1 { on_head(shape_of_face, p) } else { p }
    })?;
    Ok(true)
}

/// Moves the vertices of a shape of `m`, with the light they catch.
fn deform(m: &mut Model, shape: usize, rest: &[M34], f: &(impl Fn(V3) -> V3 + Sync)) -> Result<()> {
    let s = m.shapes[shape].clone();
    let t = mesh::read(m, &s, rest)?;
    let (pos, nrm): (Vec<[f32; 4]>, Vec<[f32; 4]>) = (0..t.pos.len())
        .into_par_iter()
        .map(|k| {
            let p = t.pos[k];
            let at = f(p);
            const E: f32 = 0.0005;
            let j: [V3; 3] = std::array::from_fn(|a| {
                let mut q = p;
                q[a] += E;
                mul(sub(f(q), at), 1. / E)
            });
            let inv = M34(std::array::from_fn(|r| [j[0][r], j[1][r], j[2][r], 0.])).inverse();
            let n = norm(std::array::from_fn(|i| (0..3).map(|a| inv.0[a][i] * t.nrm[k][a]).sum()));
            let back = if s.vertex_skin_count <= 1 { rest[t.weights[k][0].0 as usize].inverse() } else { M34::ID };
            let (p, n) = (back.point(at), norm(back.dir(n)));
            ([p[0], p[1], p[2], 1.], [n[0], n[1], n[2], 0.])
        })
        .unzip();
    let v = &mut m.vertex_buffers[s.vertex_buffer as usize];
    mesh::set_attribute(v, "_p0", &pos)?;
    mesh::set_attribute(v, "_n0", &nrm)
}

fn speck() -> Tris {
    Tris {
        pos: vec![[0., 0.05, 0.], [0.001, 0.05, 0.], [0., 0.051, 0.]],
        nrm: vec![[0., 0., 1.]; 3],
        uv: vec![[0.5; 2]; 3],
        weights: vec![[(0, 0.); 4]; 3],
        idx: vec![0, 1, 2],
    }
}

/// The head bone if it can move vertices, or the first bone that can; and which bones can.
fn movable(head: usize, smooth: &[bool], m: &Model) -> Result<(u16, Vec<bool>)> {
    let mut b = head;
    loop {
        if smooth[b] {
            return Ok((b as u16, smooth.to_vec()));
        }
        let up = m.skeleton.bones[b].parent as usize;
        if up >= m.skeleton.bones.len() || up == b {
            break;
        }
        b = up;
    }
    anyhow_ext::bail!("no bone of the head can carry hair")
}

fn push(m: &mut Model, mut s: Shape) {
    s.index = m.shapes.len() as u16;
    m.shapes.push(s);
}

/// Link's hair texture has the hair band in it, which isn't hair-coloured and stays.
fn recolour_hair(i: &Image, to: super::look::Rgb) -> Image {
    let mean = face::luma(face::linear(LINK_HAIR));
    let mut i = i.clone();
    for p in &mut i.px {
        let warm = p[0] as i32 >= p[2] as i32 + 8;
        if warm {
            *p = face::recolour(*p, to, mean);
        }
    }
    i
}

fn replace_textures(mut all: Vec<Texture>, new: &Pics, add_new: bool) -> Vec<Texture> {
    let mut names: Vec<&String> = new.keys().collect();
    names.sort();
    for n in names {
        let i = &new[n];
        match all.iter_mut().find(|t| t.name == *n) {
            Some(t) => {
                let t2 = i.to_texture(n, t.format, t.channels);
                *t = Texture { user_data: std::mem::take(&mut t.user_data), ..t2 };
            }
            None if add_new => {
                // Colour pictures are sRGB; the shine is a single channel.
                let (format, channels) = if n.contains("_Spm") || n.contains("_Sph") {
                    (0x1d01, [2, 2, 2, 2])
                } else if n.contains("_Alb") {
                    (0x1a06, [2, 3, 4, 5])
                } else {
                    (0x1a01, [2, 3, 4, 5])
                };
                all.push(i.to_texture(n, format, channels));
            }
            None => {}
        }
    }
    all
}

fn tex_file(name: &str, all: &[Texture]) -> Result<Vec<u8>> {
    tex::tex_sbfres(&format!("{name}.Tex"), &tex::bntx::write("textures", all)?)
}

/// Writes the files as a mod SWMM+ installs like any other.
pub fn write_mod(files: &BTreeMap<String, Vec<u8>>, dest: &Path) -> Result<()> {
    let mut packs: BTreeMap<&str, Vec<(&str, &Vec<u8>)>> = BTreeMap::new();
    for (path, data) in files {
        match path.split_once("//") {
            Some((pack, inner)) => packs.entry(pack).or_default().push((inner, data)),
            None => {
                let to = dest.join(path);
                fs_err::create_dir_all(to.parent().context("no folder")?)?;
                fs_err::write(to, data)?;
            }
        }
    }
    for (pack, inside) in packs {
        let mut w = roead::sarc::SarcWriter::new(roead::Endian::Little);
        for (n, d) in inside {
            w.add_file(n, d.clone());
        }
        let to = dest.join(pack);
        fs_err::create_dir_all(to.parent().context("no folder")?)?;
        fs_err::write(to, w.to_binary())?;
    }
    Ok(())
}
