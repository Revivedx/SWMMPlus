use anyhow::Context;
use itertools::Itertools;
use roead::byml::Byml;
use smartstring::alias::String;

use crate::{prelude::Mergeable, util::{parsers::try_get_vecf, DeleteMap, HashMap}};

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct TargetPosMarker {
    pub rotate:         DeleteMap<char, f32>,
    pub translate:      DeleteMap<char, f32>,
    pub unique_name:    Option<String>,
}

impl TargetPosMarker {
    pub fn id(&self) -> String {
        roead::aamp::hash_name(
            &format!(
                "{}{}",
                self.translate.values().map(|v| (v * 100000.0f32).to_string()).join(""),
                self.unique_name.clone().unwrap_or_default(),
            )
        )
        .to_string()
        .into()
    }

    /// Whether it is a whole marker, and not what a mod changed in one that is no longer there. (One of the game's has
    /// no name.)
    pub fn is_complete(&self) -> bool {
        [&self.rotate, &self.translate].iter().all(|v| ['X', 'Y', 'Z'].iter().all(|c| v.contains_key(c)))
    }
}

impl TryFrom<&Byml> for TargetPosMarker {
    type Error = anyhow::Error;

    fn try_from(value: &Byml) -> anyhow::Result<Self> {
        let map = value.as_map()
            .context("TargetPosMarker node must be HashMap")?;
        Ok(Self {
            rotate: try_get_vecf(map.get("Rotate")
                .context("TargetPosMarker must have Rotate")?)
                .context("Invalid TargetPosMarker Rotate")?,
            translate: try_get_vecf(map.get("Translate")
                .context("TargetPosMarker must have Translate")?)
                .context("Invalid TargetPosMarker Translate")?,
            unique_name: map.get("UniqueName")
                .map(|b| b.as_string()
                    .context("TargetPosMarker UniqueName must be String")
                )
                .transpose()?
                .cloned(),
        })
    }
}

impl From<TargetPosMarker> for Byml {
    fn from(val: TargetPosMarker) -> Self {
        let mut map: HashMap<String, Byml> = Default::default();
        map.insert("Rotate".into(), Byml::Map(val.rotate
            .iter()
            .map(|(k, v)| (k.to_string().into(), Byml::Float(*v)))
            .collect::<crate::util::HashMap<String, Byml>>()));
        map.insert("Translate".into(), Byml::Map(val.translate
            .iter()
            .map(|(k, v)| (k.to_string().into(), Byml::Float(*v)))
            .collect::<crate::util::HashMap<String, Byml>>()));
        match &val.unique_name {
            Some(p) => map.insert("UniqueName".into(), p.into()),
            None => None,
        };
        Byml::Map(map)
    }
}

impl Mergeable for TargetPosMarker {
    #[allow(clippy::obfuscated_if_else)]
    fn diff(&self, other: &Self) -> Self {
        Self {
            rotate: self.rotate.diff(&other.rotate),
            translate: self.translate.diff(&other.translate),
            unique_name: other.unique_name
                .ne(&self.unique_name)
                .then(|| other.unique_name.clone())
                .unwrap_or_default(),
        }
    }

    fn merge(&self, diff: &Self) -> Self {
        Self {
            rotate: self.rotate.merge(&diff.rotate),
            translate: self.translate.merge(&diff.translate),
            unique_name: diff.unique_name.clone()
                .or_else(|| self.unique_name.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use roead::byml::map;

    use super::*;

    #[test]
    fn a_marker_without_a_name_is_whole() {
        let at = |x: f32| -> Byml { map!("X" => Byml::Float(x), "Y" => Byml::Float(1.0), "Z" => Byml::Float(2.0)) };
        let marker = |x| TargetPosMarker::try_from(&map!("Rotate" => at(0.0), "Translate" => at(x))).unwrap();
        assert!(marker(1.0).is_complete());
        assert_eq!(TargetPosMarker::try_from(&Byml::from(marker(1.0))).unwrap(), marker(1.0));
        // (what a mod changed in one)
        assert!(!marker(1.0).diff(&marker(3.0)).is_complete());
    }
}
