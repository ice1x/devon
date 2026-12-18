//! The hash of a node: BLAKE3 of its canonical bytes.

use crate::Node;
use std::{fmt, str::FromStr};

/// The name of a node: the hash of its content.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hash(pub [u8; 32]);

impl Node {
    /// Same content always gives the same hash.
    pub fn hash(&self) -> Hash {
        Hash(*blake3::hash(&self.to_bytes()).as_bytes())
    }
}

/// Printed as 64 hex characters.
impl fmt::Display for Hash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for Hash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "#{:.8}", self.to_string())
    }
}

/// The text is not 64 hex characters.
#[derive(Debug, PartialEq, Eq)]
pub struct BadHash;

impl fmt::Display for BadHash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a hash is 64 hex characters")
    }
}

impl std::error::Error for BadHash {}

impl FromStr for Hash {
    type Err = BadHash;

    fn from_str(s: &str) -> Result<Self, BadHash> {
        let mut out = [0; 32];
        if s.len() != 64 || !s.is_ascii() {
            return Err(BadHash);
        }
        for (byte, i) in out.iter_mut().zip((0..64).step_by(2)) {
            *byte = u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| BadHash)?;
        }
        Ok(Hash(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;

    fn int(n: i64) -> Node {
        Node::new(Kind::Int(n), [])
    }

    #[test]
    fn the_same_content_gives_the_same_hash() {
        assert_eq!(int(5).hash(), int(5).hash());
        assert_ne!(int(5).hash(), int(6).hash());
        let (a, b) = (int(1).hash(), int(2).hash());
        assert_ne!(
            Node::new(Kind::Add, [a, b]).hash(),
            Node::new(Kind::Add, [b, a]).hash()
        );
        assert_ne!(
            Node::new(Kind::Add, [a, b]).hash(),
            Node::new(Kind::Mul, [a, b]).hash()
        );
    }

    #[test]
    fn the_hash_is_blake3_of_the_canonical_bytes() {
        let node = int(5);
        assert_eq!(node.hash().0, *blake3::hash(&node.to_bytes()).as_bytes());
        // A fixed value: it changes only if the byte format changes.
        assert_eq!(
            node.hash().to_string(),
            "0feb54658fccedc9aa43b84a60ad75f71f49b35575dec76dcf803c52a3012a97"
        );
    }

    #[test]
    fn a_hash_is_printed_and_read_as_hex() {
        let hash = int(5).hash();
        let text = hash.to_string();
        assert_eq!(text.len(), 64);
        assert_eq!(text.parse(), Ok(hash));
        assert_eq!(format!("{hash:?}"), format!("#{}", &text[..8]));
    }

    #[test]
    fn bad_hash_text_is_rejected() {
        for bad in [
            "",
            "abc",
            &"g".repeat(64),
            &"a".repeat(63),
            &"a".repeat(65),
            &"é".repeat(32),
        ] {
            assert_eq!(bad.parse::<Hash>(), Err(BadHash), "{bad}");
        }
        assert_eq!(BadHash.to_string(), "a hash is 64 hex characters");
    }
}
