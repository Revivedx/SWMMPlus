//! Reading the files of a mod's package. UKMM stores each one as CBOR of `ResourceData`, in the shape its types had when
//! the package was made, and some of those shapes have changed since:
//!
//! - before 0.8.0 the recipes of `CookData` were plain BYML
//! - before 0.9.0 the `model_data` of a `.bmodellist` was a list without numbers
//! - before 0.10.0 a BYML map was called `Hash`
//! - before 0.15.0 the values of `StatusEffectList` had no index, and a weapon of `LevelSensor` had its bonus beside its
//!   value and not in its key
//! - until January 2025 the points of `LevelSensor` had no place in their list
//!
//! What today's types refuse is read again here with those shapes. Most of them hold the changes to the game's file, so
//! some can only be told apart with that file at hand (`base`).
use std::{collections::BTreeMap, fmt};

use roead::{aamp::*, byml::Byml};
use serde::{
    de::{self, value::Error as ShapeError, DeserializeSeed, Error as _, IntoDeserializer, Visitor},
    Deserialize, Deserializer,
};
use smartstring::alias::String;

use crate::{
    actor::params::modellist::{ModelData, ModelList},
    cooking::{data::CookData, recipe::Recipe, single_recipe::SingleRecipe, system::System},
    eco::{
        level::{LevelSensor, WeaponSeries},
        status::{StatusEffectList, StatusEffectValues},
    },
    prelude::Mergeable,
    resource::{MergeableResource, ResourceData},
    util::{merge_byml_shallow, DeleteMap, DeleteVec, IndexMap},
};

/// Why a stored file can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredError {
    /// The data is cut or damaged.
    Damaged(std::string::String),
    /// The data is whole, but its shape is none that we know.
    UnknownShape(std::string::String),
}

impl fmt::Display for StoredError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // (without the list of all the names there are today)
            Self::Damaged(e) | Self::UnknownShape(e) => f.write_str(e.split(", expected one of").next().unwrap_or(e)),
        }
    }
}

impl std::error::Error for StoredError {}

/// Reads a file as a mod's package stores it (decompressed), also in the shapes of older versions of UKMM. `base` is the
/// file that a change is for, where there is one.
pub fn read_stored(
    data: &[u8],
    base: Option<&MergeableResource>,
) -> Result<ResourceData, StoredError> {
    let error = match minicbor_ser::from_slice::<ResourceData>(data) {
        Ok(resource) => return Ok(resource),
        Err(e) => e.to_string(),
    };
    // (these have the same shape in every version, and can be hundreds of MB)
    if matches!(kind(data), Some("Binary" | "Sarc" | "LayoutArchive" | "FontArchive" | "BinaryOverride")) {
        return Err(StoredError::Damaged(error));
    }
    let Some(value) = Value::parse(data) else {
        return Err(StoredError::Damaged("it isn't whole".into()));
    };
    let old = |e: ShapeError| StoredError::UnknownShape(e.to_string());
    let Some((name, content)) = value.mergeable() else {
        return Err(StoredError::UnknownShape(error));
    };
    let resource = match (name, base) {
        ("ModelList", base) => {
            let base = match base {
                Some(MergeableResource::ModelList(base)) => Some(base.as_ref()),
                _ => None,
            };
            MergeableResource::ModelList(Box::new(model_list(content, base).map_err(old)?))
        }
        ("LevelSensor", base) => {
            let base = match base {
                Some(MergeableResource::LevelSensor(base)) => Some(base.as_ref()),
                _ => None,
            };
            MergeableResource::LevelSensor(Box::new(level_sensor(content, base).map_err(old)?))
        }
        ("StatusEffectList", Some(MergeableResource::StatusEffectList(base))) => {
            MergeableResource::StatusEffectList(Box::new(status_effects(content, base).map_err(old)?))
        }
        ("CookData", Some(MergeableResource::CookData(base))) => {
            MergeableResource::CookData(Box::new(cook_data(content, base).map_err(old)?))
        }
        _ => return ResourceData::deserialize(value).map_err(old),
    };
    Ok(ResourceData::Mergeable(resource))
}

/// What a stored file holds, from its first names only: `Binary`, `Sarc` or the name of a mergeable resource.
fn kind(data: &[u8]) -> Option<&str> {
    let mut parser = Parser { data, at: 0 };
    let mut name = || match parser.head()? {
        (5, Some(1)) => parser.string(),
        _ => None,
    };
    match name()? {
        "Mergeable" => name(),
        other => Some(other),
    }
}

/// What the old lists of changes do to a list: what they delete goes, and what's new goes to the front.
fn changed<T: Clone + PartialEq>(base: &[T], changes: &[(T, bool)]) -> Vec<T> {
    base.iter().cloned().collect::<DeleteVec<T>>().merge(&changes.iter().cloned().collect()).into_iter().collect()
}

fn model_list(content: Value<'_>, base: Option<&ModelList>) -> Result<ModelList, ShapeError> {
    #[derive(Deserialize)]
    struct Old {
        controller_info: ParameterObject,
        attention: ParameterObject,
        model_data: Vec<(ParameterList, bool)>,
        anm_target: BTreeMap<usize, ParameterList>,
        locators: DeleteVec<ParameterObject>,
    }
    if let Ok(list) = ModelList::deserialize(content.clone()) {
        return Ok(list);
    }
    let old = Old::deserialize(content)?;
    let changes = old
        .model_data
        .iter()
        .map(|(list, del)| Ok((ModelData::try_from(list).map_err(ShapeError::custom)?, *del)))
        .collect::<Result<Vec<_>, ShapeError>>()?;
    let model_data = match base {
        Some(base) => {
            let models: Vec<ModelData> = base.model_data.values().cloned().collect();
            // One that was changed is stored as one deleted and one new. It has to stay in its place, which the old list
            // doesn't say: the first model is the actor's own.
            let mut new = changes.iter().filter(|(_, del)| !del).map(|(model, _)| model);
            let gone: Vec<&ModelData> = changes.iter().filter(|(_, del)| *del).map(|(model, _)| model).collect();
            let mut after: Vec<ModelData> = Vec::with_capacity(models.len());
            for model in &models {
                // (another version of the game can have other units)
                match gone.iter().any(|m| *m == model || m.folder == model.folder && !models.contains(m)) {
                    true => after.extend(new.next().cloned()),
                    false => after.push(model.clone()),
                }
            }
            for model in new {
                if !after.contains(model) {
                    after.push(model.clone());
                }
            }
            after
                .into_iter()
                .enumerate()
                .filter_map(|(i, model)| {
                    match base.model_data.get(&i) {
                        Some(was) if *was == model => None,
                        Some(was) => Some((i, was.diff(&model))),
                        None => Some((i, model)),
                    }
                })
                .collect()
        }
        None => changes.into_iter().filter(|(_, del)| !del).map(|(model, _)| model).enumerate().collect(),
    };
    Ok(ModelList {
        controller_info: old.controller_info,
        attention: old.attention,
        model_data,
        anm_target: old.anm_target,
        locators: old.locators,
    })
}

fn level_sensor(content: Value<'_>, base: Option<&LevelSensor>) -> Result<LevelSensor, ShapeError> {
    type Points = DeleteMap<String, (f32, usize)>;
    type OldPoints = IndexMap<String, (f32, bool)>;
    type Weapons = DeleteMap<String, DeleteMap<String, WeaponSeries>>;
    #[derive(Deserialize)]
    struct OldWeaponSeries {
        actors: IndexMap<String, ((i32, f32), bool)>,
        not_rank_up: bool,
    }
    type OldWeapons = IndexMap<String, (IndexMap<String, (OldWeaponSeries, bool)>, bool)>;

    // A point keeps the game's place, and a new one goes after all of the game's.
    fn placed(old: OldPoints, base: Option<&Points>) -> Points {
        let mut next = base.and_then(|b| b.values().map(|(_, i)| i + 1).max()).unwrap_or(0);
        old.into_iter()
            .map(|(name, (value, del))| {
                let place = base.and_then(|b| b.get(&name)).map(|(_, i)| *i).unwrap_or_else(|| {
                    next += 1;
                    next - 1
                });
                (name, (value, place), del)
            })
            .collect()
    }
    let points = |value: Value<'_>, base: Option<&Points>| -> Result<Points, ShapeError> {
        Points::deserialize(value.clone()).or_else(|_| Ok(placed(OldPoints::deserialize(value)?, base)))
    };
    let mut fields = content.fields()?;
    let mut field = |name: &'static str| fields.remove(name).ok_or_else(|| ShapeError::missing_field(name));
    let enemy = field("enemy")?;
    let weapon = field("weapon")?;
    Ok(LevelSensor {
        enemy: match DeleteMap::<String, Points>::deserialize(enemy.clone()) {
            Ok(enemy) => enemy,
            Err(_) => {
                IndexMap::<String, (OldPoints, bool)>::deserialize(enemy)?
                    .into_iter()
                    .map(|(species, (old, del))| {
                        let points = placed(old, base.and_then(|b| b.enemy.get(&species)));
                        (species, points, del)
                    })
                    .collect()
            }
        },
        flag: points(field("flag")?, base.map(|b| &b.flag))?,
        setting: points(field("setting")?, base.map(|b| &b.setting))?,
        weapon: match Weapons::deserialize(weapon.clone()) {
            Ok(weapon) => weapon,
            Err(_) => {
                OldWeapons::deserialize(weapon)?
                    .into_iter()
                    .map(|(series, (types, del))| {
                        let types = types
                            .into_iter()
                            .map(|(actor_type, (old, del))| {
                                let actors = old
                                    .actors
                                    .into_iter()
                                    .map(|(name, ((plus, value), del))| ((name, plus), value, del))
                                    .collect();
                                (actor_type, WeaponSeries { actors, not_rank_up: old.not_rank_up }, del)
                            })
                            .collect();
                        (series, types, del)
                    })
                    .collect()
            }
        },
    })
}

fn status_effects(content: Value<'_>, base: &StatusEffectList) -> Result<StatusEffectList, ShapeError> {
    #[derive(Deserialize)]
    enum Old {
        Special,
        Normal(Vec<(f32, bool)>),
    }
    if let Ok(list) = StatusEffectList::deserialize(content.clone()) {
        return Ok(list);
    }
    BTreeMap::<String, Old>::deserialize(content)?
        .into_iter()
        .map(|(effect, old)| {
            let values = match (old, base.0.get(&effect)) {
                (Old::Normal(changes), Some(StatusEffectValues::Normal(base))) => {
                    let mut was: Vec<(i32, f32)> = base.iter().copied().collect();
                    was.sort_by_key(|(i, _)| *i);
                    let was: Vec<f32> = was.into_iter().map(|(_, v)| v).collect();
                    let now = changed(&was, &changes).into_iter().enumerate();
                    StatusEffectValues::Normal(base.diff(&now.map(|(i, v)| (i as i32, v)).collect()))
                }
                (Old::Normal(changes), _) => {
                    let new = changes.into_iter().filter(|(_, del)| !del).enumerate();
                    StatusEffectValues::Normal(new.map(|(i, (v, _))| (i as i32, v)).collect())
                }
                (Old::Special, _) => StatusEffectValues::Special,
            };
            Ok((effect, values))
        })
        .collect::<Result<_, _>>()
        .map(StatusEffectList)
}

fn cook_data(content: Value<'_>, base: &CookData) -> Result<CookData, ShapeError> {
    #[derive(Deserialize)]
    struct Old {
        recipes: Vec<(Byml, bool)>,
        single_recipes: Vec<(Byml, bool)>,
        system: Byml,
    }
    if let Ok(data) = CookData::deserialize(content.clone()) {
        return Ok(data);
    }
    let old = Old::deserialize(content)?;
    let system = match &old.system {
        Byml::Map(_) | Byml::Null => merge_byml_shallow(&base.system.clone().into(), &old.system),
        _ => return Err(ShapeError::custom("the cooking system isn't a map")),
    };
    Ok(CookData {
        recipes: old
            .recipes
            .iter()
            .map(|(recipe, del)| Ok((Recipe::try_from(recipe).map_err(ShapeError::custom)?, *del)))
            .collect::<Result<_, ShapeError>>()?,
        single_recipes: old
            .single_recipes
            .iter()
            .map(|(recipe, del)| Ok((SingleRecipe::try_from(recipe).map_err(ShapeError::custom)?, *del)))
            .collect::<Result<_, ShapeError>>()?,
        system: base.system.diff(&System::try_from(&system).map_err(ShapeError::custom)?),
    })
}

/// CBOR without a type. As a deserializer it gives today's types what they expect, a `Byml::Map` for a `Byml::Hash`.
#[derive(Debug, Clone, PartialEq)]
enum Value<'a> {
    Null,
    Bool(bool),
    Unsigned(u64),
    Signed(i64),
    F32(f32),
    F64(f64),
    Str(&'a str),
    Bytes(&'a [u8]),
    Array(Vec<Value<'a>>),
    Map(Vec<(Value<'a>, Value<'a>)>),
}

struct Parser<'a> {
    data: &'a [u8],
    at:   usize,
}

/// Deeper than any file goes; a damaged one could ask for more than the stack has.
const MAX_DEPTH: usize = 200;

impl<'a> Parser<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(bytes)
    }

    /// The type of the next item and its number, which is `None` for an item without a length.
    fn head(&mut self) -> Option<(u8, Option<u64>)> {
        let first = self.bytes(1)?[0];
        let number = match first & 0x1F {
            n @ 0..=23 => n as u64,
            24 => self.bytes(1)?[0] as u64,
            25 => u16::from_be_bytes(self.bytes(2)?.try_into().ok()?) as u64,
            26 => u32::from_be_bytes(self.bytes(4)?.try_into().ok()?) as u64,
            27 => u64::from_be_bytes(self.bytes(8)?.try_into().ok()?),
            31 => return Some((first >> 5, None)),
            _ => return None,
        };
        Some((first >> 5, Some(number)))
    }

    fn string(&mut self) -> Option<&'a str> {
        match self.head()? {
            (3, Some(len)) => std::str::from_utf8(self.bytes(len.try_into().ok()?)?).ok(),
            _ => None,
        }
    }

    fn end(&mut self) -> bool {
        let end = self.data.get(self.at) == Some(&0xFF);
        self.at += end as usize;
        end
    }

    fn items<T>(&mut self, len: Option<u64>, mut item: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let mut items = Vec::new();
        while match len {
            Some(len) => (items.len() as u64) < len,
            None => !self.end(),
        } {
            items.push(item(self)?);
        }
        Some(items)
    }

    fn value(&mut self, depth: usize) -> Option<Value<'a>> {
        if depth == MAX_DEPTH {
            return None;
        }
        let start = *self.data.get(self.at)?;
        Some(match self.head()? {
            (0, Some(n)) => Value::Unsigned(n),
            (1, Some(n)) => Value::Signed(-1 - i64::try_from(n).ok()?),
            (2, Some(len)) => Value::Bytes(self.bytes(len.try_into().ok()?)?),
            (3, Some(len)) => Value::Str(std::str::from_utf8(self.bytes(len.try_into().ok()?)?).ok()?),
            (4, len) => Value::Array(self.items(len, |p| p.value(depth + 1))?),
            (5, len) => Value::Map(self.items(len, |p| Some((p.value(depth + 1)?, p.value(depth + 1)?)))?),
            (7, Some(n)) => {
                match start {
                    0xF4 | 0xF5 => Value::Bool(start == 0xF5),
                    0xF6 | 0xF7 => Value::Null,
                    0xFA => Value::F32(f32::from_bits(n as u32)),
                    0xFB => Value::F64(f64::from_bits(n)),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
}

impl<'a> Value<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        Parser { data, at: 0 }.value(0)
    }

    /// The name and the content of `ResourceData::Mergeable`.
    fn mergeable(&self) -> Option<(&'a str, Value<'a>)> {
        fn variant<'v, 'a>(value: &'v Value<'a>) -> Option<(&'a str, &'v Value<'a>)> {
            match value {
                Value::Map(map) => match map.as_slice() {
                    [(Value::Str(name), content)] => Some((name, content)),
                    _ => None,
                },
                _ => None,
            }
        }
        match variant(self)? {
            ("Mergeable", resource) => variant(resource).map(|(name, content)| (name, content.clone())),
            _ => None,
        }
    }

    fn fields(self) -> Result<BTreeMap<&'a str, Value<'a>>, ShapeError> {
        match self {
            Value::Map(map) => {
                map.into_iter()
                    .map(|(key, value)| match key {
                        Value::Str(key) => Ok((key, value)),
                        _ => Err(ShapeError::custom("a field without a name")),
                    })
                    .collect()
            }
            _ => Err(ShapeError::custom("not a map")),
        }
    }
}

impl<'de> IntoDeserializer<'de, ShapeError> for Value<'de> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

impl<'de> Deserializer<'de> for Value<'de> {
    type Error = ShapeError;

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit unit_struct map struct
        identifier ignored_any
    }

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self {
            Value::Null => visitor.visit_unit(),
            Value::Bool(v) => visitor.visit_bool(v),
            Value::Unsigned(v) => visitor.visit_u64(v),
            Value::Signed(v) => visitor.visit_i64(v),
            Value::F32(v) => visitor.visit_f32(v),
            Value::F64(v) => visitor.visit_f64(v),
            Value::Str(v) => visitor.visit_borrowed_str(v),
            Value::Bytes(v) => visitor.visit_borrowed_bytes(v),
            Value::Array(items) => {
                let mut seq = de::value::SeqDeserializer::new(items.into_iter());
                let value = visitor.visit_seq(&mut seq)?;
                seq.end().map(|_| value)
            }
            Value::Map(items) => {
                let mut map = de::value::MapDeserializer::new(items.into_iter());
                let value = visitor.visit_map(&mut map)?;
                map.end().map(|_| value)
            }
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self {
            Value::Null => visitor.visit_none(),
            value => visitor.visit_some(value),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self {
            Value::Bytes(v) => visitor.visit_seq(de::value::SeqDeserializer::new(v.iter().copied())),
            value => value.deserialize_any(visitor),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let (variant, content) = match self {
            Value::Str(variant) => (variant, None),
            Value::Map(map) if map.len() == 1 => match map.into_iter().next() {
                Some((Value::Str(variant), content)) => (variant, Some(content)),
                _ => return Err(ShapeError::custom(format_args!("a {name} without a name"))),
            },
            _ => return Err(ShapeError::custom(format_args!("a {name} without a name"))),
        };
        let variant = match (name, variant) {
            ("Byml", "Hash") => "Map",
            (_, variant) => variant,
        };
        visitor.visit_enum(Variant { variant, content })
    }
}

struct Variant<'de> {
    variant: &'de str,
    content: Option<Value<'de>>,
}

impl<'de> de::EnumAccess<'de> for Variant<'de> {
    type Error = ShapeError;
    type Variant = Content<'de>;

    fn variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<(S::Value, Self::Variant), Self::Error> {
        Ok((seed.deserialize(Value::Str(self.variant))?, Content(self.content)))
    }
}

struct Content<'de>(Option<Value<'de>>);

impl<'de> Content<'de> {
    fn value(self) -> Result<Value<'de>, ShapeError> {
        self.0.ok_or_else(|| ShapeError::custom("a name without its content"))
    }
}

impl<'de> de::VariantAccess<'de> for Content<'de> {
    type Error = ShapeError;

    fn unit_variant(self) -> Result<(), Self::Error> {
        match self.0 {
            None | Some(Value::Null) => Ok(()),
            Some(_) => Err(ShapeError::custom("a name with content it shouldn't have")),
        }
    }

    fn newtype_variant_seed<S: DeserializeSeed<'de>>(self, seed: S) -> Result<S::Value, Self::Error> {
        seed.deserialize(self.value()?)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.value()?.deserialize_seq(visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.value()?.deserialize_any(visitor)
    }
}

#[allow(clippy::unwrap_used)]
#[cfg(test)]
mod tests {
    use roead::byml::map;
    use serde::Serialize;

    use super::*;

    /// `Byml` as roead had it before May 2023.
    #[derive(Serialize)]
    enum OldByml {
        String(&'static str),
        Array(Vec<OldByml>),
        Hash(IndexMap<&'static str, OldByml>),
        I32(i32),
        Float(f32),
        Null,
    }

    fn hash(entries: Vec<(&'static str, OldByml)>) -> OldByml {
        OldByml::Hash(entries.into_iter().collect())
    }

    #[derive(Serialize)]
    enum Stored<T> {
        Mergeable(T),
    }

    fn store(name: &'static str, content: impl Serialize) -> Vec<u8> {
        minicbor_ser::to_vec(&Stored::Mergeable([(name, content)].into_iter().collect::<IndexMap<_, _>>())).unwrap()
    }

    fn read(data: &[u8], base: Option<MergeableResource>) -> MergeableResource {
        assert!(minicbor_ser::from_slice::<ResourceData>(data).is_err(), "today's reader takes it already");
        read_stored(data, base.as_ref()).unwrap().take_mergeable().unwrap()
    }

    #[test]
    fn hash_is_read_as_map() {
        let old = hash(vec![
            ("Name", OldByml::String("Obj_Test")),
            // (a key with the variant's old name stays a key)
            ("Hash", hash(vec![("Hash", OldByml::I32(-7))])),
            ("Gone", OldByml::Null),
            ("List", OldByml::Array(vec![hash(vec![]), OldByml::Float(0.5)])),
        ]);
        let new = map!(
            "Name" => Byml::String("Obj_Test".into()),
            "Hash" => map!("Hash" => Byml::I32(-7)),
            "Gone" => Byml::Null,
            "List" => Byml::Array(vec![Byml::Map(Default::default()), Byml::Float(0.5)]),
        );
        let read = read(&store("GenericByml", old), None);
        assert_eq!(read, MergeableResource::GenericByml(Box::new(new)));
    }

    #[test]
    fn hash_inside_other_types() {
        #[derive(Serialize)]
        struct EntryPos {
            rotate: OldByml,
            translate: OldByml,
            player_state: Option<&'static str>,
        }
        #[derive(Serialize)]
        struct Static {
            general: BTreeMap<&'static str, Vec<(OldByml, bool)>>,
            start_pos: BTreeMap<&'static str, (BTreeMap<&'static str, (EntryPos, bool)>, bool)>,
        }
        let entry = EntryPos { rotate: OldByml::Float(1.5), translate: hash(vec![("X", OldByml::Float(2.0))]), player_state: None };
        let old = Static {
            general: [("Things", vec![(hash(vec![("A", OldByml::I32(1))]), true)])].into(),
            start_pos: [("Dungeon000", ([("Entrance", (entry, false))].into(), false))].into(),
        };
        let MergeableResource::Static(read) = read(&store("Static", old), None) else { panic!() };
        assert!(read.general["Things"].is_delete(map!("A" => Byml::I32(1))).unwrap());
        let entry = read.start_pos.get(String::from("Dungeon000")).unwrap().get(String::from("Entrance")).unwrap();
        assert_eq!(entry.translate, map!("X" => Byml::Float(2.0)));
        assert_eq!(entry.player_state, None);
    }

    #[derive(Serialize)]
    struct OldModelList {
        controller_info: ParameterObject,
        attention: ParameterObject,
        model_data: Vec<(ParameterList, bool)>,
        anm_target: BTreeMap<usize, ParameterList>,
        locators: Vec<(ParameterObject, bool)>,
    }

    fn model(folder: &str, units: &[&str]) -> ModelData {
        ModelData {
            folder: folder.into(),
            units: units.iter().map(|unit| ((*unit).into(), "Root".into())).collect(),
        }
    }

    fn old_model_list(model_data: Vec<(ModelData, bool)>) -> Vec<u8> {
        store("ModelList", OldModelList {
            controller_info: ParameterObject::new().with_parameter("AddColor", Parameter::I32(3)),
            attention: Default::default(),
            model_data: model_data.into_iter().map(|(m, del)| (m.into(), del)).collect(),
            anm_target: Default::default(),
            locators: vec![(ParameterObject::new(), true)],
        })
    }

    #[test]
    fn model_list_gets_its_numbers() {
        let (a, b, new) = (model("Body", &["Body", "Skin"]), model("Hat", &["Hat"]), model("NewHat", &["Hat", "Band"]));
        let base = ModelList { model_data: [a.clone(), b.clone()].into_iter().enumerate().collect(), ..Default::default() };
        let merged = |changes| {
            let MergeableResource::ModelList(change) =
                read(&old_model_list(changes), Some(MergeableResource::ModelList(Box::new(base.clone()))))
            else {
                panic!()
            };
            assert_eq!(change.controller_info.get("AddColor"), Some(&Parameter::I32(3)));
            (change.model_data.keys().copied().collect::<Vec<_>>(), base.merge(&change).model_data.into_values().collect::<Vec<_>>())
        };
        // the second model changed, and not the first; a new one; a model with one unit less; another version's units
        assert_eq!(merged(vec![(new.clone(), false), (b.clone(), true)]), (vec![1], vec![a.clone(), new.clone()]));
        assert_eq!(merged(vec![(new.clone(), false)]), (vec![2], vec![a.clone(), b.clone(), new.clone()]));
        let less = model("Body", &["Body"]);
        assert_eq!(merged(vec![(less.clone(), false), (a.clone(), true)]), (vec![0], vec![less.clone(), b.clone()]));
        let other = model("Body", &["Body", "Skin", "Eyes"]);
        assert_eq!(merged(vec![(new.clone(), false), (other, true)]), (vec![0], vec![new.clone(), b.clone()]));
        // an actor of the mod's own
        let MergeableResource::ModelList(own) = read(&old_model_list(vec![(a.clone(), false), (b.clone(), false)]), None) else {
            panic!()
        };
        assert_eq!(own.model_data, [(0, a), (1, b)].into());
    }

    #[test]
    fn level_sensor_gets_its_places() {
        #[derive(Serialize)]
        struct Weapons<A> {
            actors: A,
            not_rank_up: bool,
        }
        #[derive(Serialize)]
        struct Sensor<W> {
            enemy: IndexMap<&'static str, (IndexMap<&'static str, (f32, bool)>, bool)>,
            flag: IndexMap<&'static str, (f32, bool)>,
            setting: IndexMap<&'static str, (f32, bool)>,
            weapon: IndexMap<&'static str, (IndexMap<&'static str, (Weapons<W>, bool)>, bool)>,
        }
        let sensor = |change: bool| {
            let mut points = vec![("First", 1.0), ("Second", 2.0), ("Third", 3.0)];
            if change {
                points[1].1 = 20.0;
                points.push(("Fourth", 4.0));
            }
            let points = |name: &str, value: &str| -> Byml {
                points
                    .iter()
                    .map(|(n, v)| -> Byml { map!(name => Byml::String((*n).into()), value => Byml::Float(*v)) })
                    .collect::<Vec<_>>()
                    .into()
            };
            let weapon = map!("name" => Byml::String("Sword".into()), "plus" => Byml::I32(2), "value" => Byml::Float(if change { 9.0 } else { 5.0 }));
            let byml: Byml = map!(
                "enemy" => Byml::Array(vec![map!("species" => Byml::String("Bokoblin".into()), "actors" => points("name", "value"))]),
                "flag" => points("name", "point"),
                "setting" => map!("Scale" => Byml::Float(1.0)),
                "weapon" => Byml::Array(vec![map!(
                    "actorType" => Byml::String("WeaponSword".into()), "series" => Byml::String("Iron".into()),
                    "not_rank_up" => Byml::Bool(false), "actors" => Byml::Array(vec![weapon])
                )]),
            );
            LevelSensor::try_from(&byml).unwrap()
        };
        fn stored<W: Serialize>(actors: W) -> Vec<u8> {
            let points: IndexMap<_, _> = [("Second", (20.0, false)), ("Fourth", (4.0, false))].into_iter().collect();
            let weapons = Weapons { actors, not_rank_up: false };
            store("LevelSensor", Sensor {
                enemy: [("Bokoblin", (points.clone(), false))].into_iter().collect(),
                flag: points,
                setting: Default::default(),
                weapon: [("Iron", ([("WeaponSword", (weapons, false))].into_iter().collect(), false))].into_iter().collect(),
            })
        }
        let before_0_15: IndexMap<_, _> = [("Sword", ((2, 9.0f32), false))].into_iter().collect();
        let after_0_15: IndexMap<_, _> = [(("Sword", 2), (9.0f32, false))].into_iter().collect();
        for old in [stored(before_0_15), stored(after_0_15)] {
            let base = sensor(false);
            let MergeableResource::LevelSensor(change) = read(&old, Some(MergeableResource::LevelSensor(Box::new(base.clone()))))
            else {
                panic!()
            };
            assert_eq!(Byml::from(base.merge(&change)), Byml::from(sensor(true)));
        }
    }

    #[test]
    fn status_effects_get_their_index() {
        #[derive(Serialize)]
        enum Old {
            Special,
            Normal(Vec<(f32, bool)>),
        }
        let list = |values: &[f32]| {
            StatusEffectList(
                [
                    ("Speed".into(), StatusEffectValues::Normal(values.iter().enumerate().map(|(i, v)| (i as i32, *v)).collect())),
                    ("Fire".into(), StatusEffectValues::Special),
                ]
                .into(),
            )
        };
        let changes = [("Speed", Old::Normal(vec![(1.5, false), (1.0, true)])), ("Fire", Old::Special)];
        let old = store("StatusEffectList", changes.into_iter().collect::<BTreeMap<_, _>>());
        let base = list(&[1.0, 1.7, 1.9]);
        let MergeableResource::StatusEffectList(change) = read(&old, Some(MergeableResource::StatusEffectList(Box::new(base.clone()))))
        else {
            panic!()
        };
        assert_eq!(base.merge(&change), list(&[1.5, 1.7, 1.9]));
        assert!(matches!(read_stored(&old, None), Err(StoredError::UnknownShape(_))));
    }

    #[test]
    fn recipes_from_before_their_types() {
        #[derive(Serialize)]
        struct Old {
            recipes: Vec<(OldByml, bool)>,
            single_recipes: Vec<(OldByml, bool)>,
            system: OldByml,
        }
        let recipe = |actor: i32, hb: i32| -> Byml {
            map!("Recipe" => Byml::I32(actor), "HB" => Byml::I32(hb), "Tags" => Byml::Array(vec![Byml::Array(vec![Byml::I32(5)])]))
        };
        let old_recipe = |actor: i32, hb: i32| {
            hash(vec![
                ("Recipe", OldByml::I32(actor)),
                ("HB", OldByml::I32(hb)),
                ("Tags", OldByml::Array(vec![OldByml::Array(vec![OldByml::I32(5)])])),
            ])
        };
        let data = |hb: i32, falr: i32| {
            let byml: Byml = map!(
                "Recipes" => Byml::Array(vec![recipe(1, hb), recipe(2, 4)]),
                "SingleRecipes" => Byml::Array(vec![]),
                "System" => map!(
                    "CEI" => Byml::Array(vec![]), "FA" => Byml::String("Fairy".into()), "FALR" => Byml::I32(falr),
                    "FALRMR" => Byml::Float(1.0), "FCA" => Byml::String("Fail".into()), "LRMR" => Byml::Float(2.0),
                    "MEA" => Byml::String("Monster".into()), "NMMR" => Byml::Array(vec![Byml::Float(1.5)]),
                    "NMSSR" => Byml::Array(vec![Byml::I32(5)]), "SFALR" => Byml::I32(6), "SSAET" => Byml::I32(7),
                ),
            );
            CookData::try_from(&byml).unwrap()
        };
        let old = store("CookData", Old {
            recipes: vec![(old_recipe(1, 30), false), (old_recipe(1, 3), true)],
            single_recipes: vec![],
            system: hash(vec![("FALR", OldByml::I32(50))]),
        });
        let base = data(3, 5);
        let MergeableResource::CookData(change) = read(&old, Some(MergeableResource::CookData(Box::new(base.clone())))) else {
            panic!()
        };
        assert_eq!(base.merge(&change), data(30, 50));
    }

    #[test]
    fn what_cant_be_read_says_why() {
        // The animation sequences of before April 2026 have no reader any more.
        let old = store("AS", IndexMap::from_iter([("root", Some(1)), ("common_params", None)]));
        assert!(matches!(read_stored(&old, None), Err(StoredError::UnknownShape(_))));
        let whole = store("GenericByml", hash(vec![("Name", OldByml::String("Obj_Test"))]));
        for end in 0..whole.len() {
            assert!(matches!(read_stored(&whole[..end], None), Err(StoredError::Damaged(_))), "{end}");
        }
        let binary = minicbor_ser::to_vec(&ResourceData::Binary(vec![200; 50])).unwrap();
        assert!(matches!(read_stored(&binary[..20], None), Err(StoredError::Damaged(_))));
        assert!(matches!(read_stored(&[0x81; 5000], None), Err(StoredError::Damaged(_))));
        // lengths far beyond the data
        assert!(matches!(read_stored(&[0xBB, 255, 255, 255, 255, 255, 255, 255, 255], None), Err(StoredError::Damaged(_))));
    }

    /// The second reader gives what the first one does, for what both can read.
    #[test]
    fn both_readers_agree() {
        let actor = crate::actor::params::link::ActorLink::default();
        let texts = crate::message::MessagePack(
            [(
                "ActorType/Test".into(),
                serde_json::from_str(
                    r#"{"group_count":1,"atr1_unknown":4,"entries":{"A_Name":{"attributes":"00000000","contents":[{"text":"Hi"}]}}}"#,
                )
                .unwrap(),
            )]
            .into(),
        );
        let byml = map!(
            "I" => Byml::I32(i32::MIN), "U" => Byml::U32(u32::MAX), "L" => Byml::I64(i64::MIN), "D" => Byml::Double(0.1),
            "B" => Byml::BinaryData(vec![0, 24, 255]), "N" => Byml::Null, "T" => Byml::Bool(true), "F" => Byml::Float(-0.0),
        );
        let list = ParameterIO::new().with_object(
            "Obj",
            ParameterObject::new()
                .with_parameter("Text", Parameter::String64(Box::new("Folder".into())))
                .with_parameter("Place", Parameter::Vec3(roead::types::Vector3f { x: 1.0, y: -2.0, z: 0.5 }))
                .with_parameter("On", Parameter::Bool(false)),
        );
        let model = ModelList { model_data: [(4, model("Body", &["Skin"]))].into(), ..Default::default() };
        let all = [
            MergeableResource::ActorLink(Box::new(actor)),
            MergeableResource::MessagePack(Box::new(texts)),
            MergeableResource::GenericByml(Box::new(byml)),
            MergeableResource::GenericAamp(Box::new(list)),
            MergeableResource::ModelList(Box::new(model)),
            MergeableResource::BinaryOverride(Box::new((vec![1, 2, 200], "why".into()))),
        ];
        for resource in all.map(ResourceData::Mergeable).into_iter().chain([ResourceData::Binary(vec![9, 99, 250])]) {
            let stored = minicbor_ser::to_vec(&resource).unwrap();
            assert_eq!(ResourceData::deserialize(Value::parse(&stored).unwrap()).unwrap(), resource);
        }
    }
}
