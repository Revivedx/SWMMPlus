use anyhow_ext::{Context, Result};
use fs_err as fs;
use roead::{byml::Byml, yaz0::compress};
use uk_content::{
    prelude::{Mergeable, Resource},
    resource::{ActorInfo, MergeableResource},
};

use super::BnpConverter;

impl BnpConverter {
    pub fn handle_actorinfo(&self) -> Result<()> {
        let path = self.current_root.join("logs/actorinfo.yml");
        if path.exists() {
            log::debug!("Processing actor info log");
            let mut diff =
                super::parse_yaml(fs::read_to_string(path).context("Failed to read actorinfo log")?)
                    .context("Failed to parse actorinfo log")?
                    .into_map()
                    .context("Invalid actorinfo log: not a map")?
                    .into_iter()
                    .map(|(h, a)| -> Result<(u32, Byml)> {
                        let hash = h.parse::<u32>()?;
                        Ok((hash, a))
                    })
                    .collect::<Result<_>>()
                    .map(ActorInfo)?;
            let actorinfo = self.get_master_data("Actor/ActorInfo.product.sbyml")?;
            if let Some(MergeableResource::ActorInfo(info)) = actorinfo.as_mergeable() {
                // A Wii U log's instance sizes are the Wii U's (SWMM 0.2, by fud).
                if self.from_wiiu {
                    let master = info.clone().into_binary(self.platform.into());
                    if let Some(sizes) = crate::actor_size::Sizes::new(&master) {
                        for (hash, entry) in diff.0.iter_mut() {
                            sizes.convert_entry(*hash, entry);
                        }
                    }
                }
                fs::create_dir_all(self.current_root.join(self.content).join("Actor"))?;
                fs::write(
                    self.current_root
                        .join(self.content)
                        .join("Actor/ActorInfo.product.sbyml"),
                    compress(info.merge(&diff).into_binary(self.platform.into())),
                )?;
            }
        }
        Ok(())
    }
}
