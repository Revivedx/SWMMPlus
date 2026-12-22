//! rstb with one change: a file its size calculations can't read no longer stops the merge (README-SWMM.md).
pub use upstream::*;

pub mod calc {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    use upstream::Endian;
    pub use upstream::calc::{
        calc_from_file, calc_from_size_and_name, calc_from_slice_and_name, estimate_from_size_and_name,
    };

    /// The size of a file in memory from what it holds, or from its length alone if rstb can't read it: it takes
    /// some files' contents for granted and panics on others (SWMMPlus #33).
    pub fn estimate_from_slice_and_name<B: AsRef<[u8]>>(bytes: B, name: &str, endian: Endian) -> Option<u32> {
        let bytes = bytes.as_ref();
        catch_unwind(AssertUnwindSafe(|| {
            upstream::calc::estimate_from_slice_and_name(bytes, name, endian)
        }))
        .unwrap_or_else(|_| {
            // (SWMM+'s log.txt takes in only targets that start with "swmm" or "uk")
            log::warn!(
                target: "swmm_rstb",
                "The size of {name} was worked out from its length: its contents aren't laid out as expected"
            );
            let len = match bytes {
                [b'Y', b'a', b'z', b'0', a, b, c, d, ..] => u32::from_be_bytes([*a, *b, *c, *d]) as usize,
                _ => bytes.len(),
            };
            estimate_from_size_and_name(len, name, endian)
        })
    }
}

#[cfg(test)]
mod tests {
    use roead::byml::{Byml, Map};

    use super::{calc::*, Endian};

    const NAME: &str = "Actor/AnimationInfo/Test.baniminfo";

    fn map<const N: usize>(entries: [(&str, Byml); N]) -> Byml {
        Byml::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect::<Map>())
    }

    /// Animation info with two sword trails, one of them as given.
    fn anim_info(trail: Byml) -> Vec<u8> {
        let plain = map([("mtx", Byml::Array(vec![]))]);
        map([("Attack", map([])), ("_sword_blur", map([("Attack", trail), ("Attack2", plain)]))])
            .to_binary(roead::Endian::Little)
    }

    #[test]
    fn a_name_in_a_list_of_trails() {
        let data = anim_info(Byml::Array(vec![Byml::String("Sword".into())]));
        let size = estimate_from_slice_and_name(&data, NAME, Endian::Little);
        assert_eq!(size, estimate_from_size_and_name(data.len(), NAME, Endian::Little));
        assert!(size.unwrap() as usize > data.len());
        // packed, it is the length unpacked that counts
        assert_eq!(size, estimate_from_slice_and_name(roead::yaz0::compress(&data), NAME, Endian::Little));
    }

    #[test]
    fn a_trail_without_its_matrices() {
        let data = anim_info(map([("start", Byml::I32(1))]));
        assert!(estimate_from_slice_and_name(&data, NAME, Endian::Little).is_some());
    }

    #[test]
    fn a_good_file_is_read_as_before() {
        let data = anim_info(map([("mtx", Byml::Array(vec![Byml::I32(0); 3]))]));
        assert_eq!(
            estimate_from_slice_and_name(&data, NAME, Endian::Little),
            upstream::calc::estimate_from_slice_and_name(&data, NAME, upstream::Endian::Little)
        );
    }
}
