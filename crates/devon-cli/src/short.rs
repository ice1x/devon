//! Short forms of hashes, for people and for AI agents.

use devon_core::Hash;
use devon_store::Result;

/// The shortest form that is printed.
const MIN: usize = 8;

/// All stored hashes, sorted.
pub struct Hashes(pub Vec<Hash>);

impl Hashes {
    pub fn add(&mut self, hash: Hash) {
        if let Err(place) = self.0.binary_search(&hash) {
            self.0.insert(place, hash);
        }
    }

    /// The shortest start of a hash that no other stored hash has.
    pub fn short(&self, hash: Hash) -> String {
        let (Ok(place) | Err(place)) = self.0.binary_search(&hash);
        let (before, after) = self.0.split_at(place);
        // Only the two neighbours can share a long start with it.
        let near = before
            .last()
            .into_iter()
            .chain(after.iter().find(|other| **other != hash));
        let text = hash.to_string();
        let same = |other: &Hash| {
            let other = other.to_string();
            text.bytes()
                .zip(other.bytes())
                .take_while(|(a, b)| a == b)
                .count()
        };
        let length = near.map(same).max().map_or(MIN, |same| MIN.max(same + 1));
        text[..length].to_owned()
    }

    /// The one stored hash that starts with this text.
    pub fn find(&self, start: &str) -> Result<Hash> {
        let start = start.to_lowercase();
        let found = self
            .0
            .iter()
            .filter(|hash| hash.to_string().starts_with(&start));
        let found: Vec<_> = found.collect();
        match found[..] {
            [hash] => Ok(*hash),
            [] => Err(format!("\"{start}\" is not a name or the start of a stored hash").into()),
            _ => {
                let some: Vec<_> = found
                    .iter()
                    .take(3)
                    .map(|hash| self.short(**hash))
                    .collect();
                let (count, some) = (found.len(), some.join(", "));
                Err(format!(
                    "\"{start}\" is the start of {count} hashes ({some}, ...): give more characters"
                )
                .into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hash that starts with these bytes.
    fn hash(start: &[u8]) -> Hash {
        let mut bytes = [0xee; 32];
        bytes[..start.len()].copy_from_slice(start);
        Hash(bytes)
    }

    fn hashes() -> Hashes {
        let mut hashes = Hashes(vec![]);
        for start in [
            &[0xab, 0xcd, 0x01][..],
            &[0xab, 0xcd, 0x02],
            &[0x11, 0x22, 0x33, 0x44, 0x55, 0x60],
            &[0x11, 0x22, 0x33, 0x44, 0x55, 0x61],
            &[0x77],
        ] {
            hashes.add(hash(start));
            hashes.add(hash(start));
        }
        assert_eq!(hashes.0.len(), 5);
        hashes
    }

    #[test]
    fn a_short_form_is_8_characters_or_more_and_unique() {
        let hashes = hashes();
        assert_eq!(hashes.short(hash(&[0x77])), "77eeeeee");
        assert_eq!(hashes.short(hash(&[0xab, 0xcd, 0x01])), "abcd01ee");
        // These two are the same for 11 characters.
        assert_eq!(
            hashes.short(hash(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x60])),
            "112233445560"
        );
        assert_eq!(
            hashes.short(hash(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x61])),
            "112233445561"
        );
        // Every short form finds its own hash.
        for hash in &hashes.0 {
            assert_eq!(hashes.find(&hashes.short(*hash)).unwrap(), *hash);
        }
        assert_eq!(Hashes(vec![]).short(hash(&[0x77])), "77eeeeee");
    }

    #[test]
    fn any_unique_start_finds_the_hash() {
        let hashes = hashes();
        assert_eq!(hashes.find("7").unwrap(), hash(&[0x77]));
        assert_eq!(hashes.find("ABCD02").unwrap(), hash(&[0xab, 0xcd, 0x02]));
        let full = hash(&[0x77]).to_string();
        assert_eq!(hashes.find(&full).unwrap(), hash(&[0x77]));
    }

    #[test]
    fn a_start_that_is_not_unique_is_a_clear_error() {
        let hashes = hashes();
        let text = hashes.find("abcd").unwrap_err().to_string();
        assert_eq!(
            text,
            r#""abcd" is the start of 2 hashes (abcd01ee, abcd02ee, ...): give more characters"#
        );
        let text = hashes.find("").unwrap_err().to_string();
        assert!(
            text.starts_with(r#""" is the start of 5 hashes ("#),
            "{text}"
        );
        for none in ["78", "max", "abcd03"] {
            let text = hashes.find(none).unwrap_err().to_string();
            assert_eq!(
                text,
                format!(r#""{none}" is not a name or the start of a stored hash"#)
            );
        }
    }
}
