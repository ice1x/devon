//! Canonical bytes of a node: one node has exactly one byte form.
//!
//! Layout: version, kind tag, input count (u32), inputs (32 bytes each),
//! then the data of the kind. All numbers are little-endian.
//!
//! A type is one tag byte: 0 `Int`, 1 `Bool`, 2 `Fn`. After `Fn` comes its
//! signature: parameter count (u32), parameter types, result type.

use crate::{Hash, Kind, Node, Signature, Type};
use std::fmt;

/// The version of the byte format. It is part of every hash.
pub const VERSION: u8 = 1;

/// Why bytes are not a node.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Version(u8),
    Kind(u8),
    Type(u8),
    /// Too few or too many bytes.
    Length,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Version(v) => write!(f, "unknown format version {v}"),
            Self::Kind(k) => write!(f, "unknown kind tag {k}"),
            Self::Type(t) => write!(f, "unknown type tag {t}"),
            Self::Length => write!(f, "wrong number of bytes"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl Node {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(14 + 32 * self.inputs.len());
        out.extend([VERSION, tag(&self.kind)]);
        out.extend((self.inputs.len() as u32).to_le_bytes());
        self.inputs.iter().for_each(|h| out.extend(h.0));
        match &self.kind {
            Kind::Int(n) => out.extend(n.to_le_bytes()),
            Kind::Param { depth, index, ty } => {
                out.extend(depth.to_le_bytes());
                out.extend(index.to_le_bytes());
                write_type(&mut out, ty);
            }
            Kind::Signature(signature) => write_signature(&mut out, signature),
            _ => {}
        }
        out
    }

    pub fn from_bytes(mut bytes: &[u8]) -> Result<Self, DecodeError> {
        let b = &mut bytes;
        let [version, tag] = take(b)?;
        if version != VERSION {
            return Err(DecodeError::Version(version));
        }
        let inputs = (0..u32::from_le_bytes(take(b)?))
            .map(|_| take(b).map(Hash))
            .collect::<Result<_, _>>()?;
        let kind = match tag {
            0 => Kind::Int(i64::from_le_bytes(take(b)?)),
            1 => Kind::Add,
            2 => Kind::Mul,
            3 => Kind::Less,
            4 => Kind::If,
            5 => Kind::Loop,
            6 => Kind::Call,
            7 => Kind::Fn,
            8 => Kind::Param {
                depth: u32::from_le_bytes(take(b)?),
                index: u32::from_le_bytes(take(b)?),
                ty: read_type(b)?,
            },
            9 => Kind::Signature(read_signature(b)?),
            other => return Err(DecodeError::Kind(other)),
        };
        if b.is_empty() {
            Ok(Self { kind, inputs })
        } else {
            Err(DecodeError::Length)
        }
    }
}

fn tag(kind: &Kind) -> u8 {
    match kind {
        Kind::Int(_) => 0,
        Kind::Add => 1,
        Kind::Mul => 2,
        Kind::Less => 3,
        Kind::If => 4,
        Kind::Loop => 5,
        Kind::Call => 6,
        Kind::Fn => 7,
        Kind::Param { .. } => 8,
        Kind::Signature(_) => 9,
    }
}

fn write_signature(out: &mut Vec<u8>, signature: &Signature) {
    out.extend((signature.params.len() as u32).to_le_bytes());
    let types = signature.params.iter().chain([&signature.result]);
    types.for_each(|ty| write_type(out, ty));
}

fn write_type(out: &mut Vec<u8>, ty: &Type) {
    match ty {
        Type::Int => out.push(0),
        Type::Bool => out.push(1),
        Type::Fn(signature) => {
            out.push(2);
            write_signature(out, signature);
        }
    }
}

fn read_signature(b: &mut &[u8]) -> Result<Signature, DecodeError> {
    let params = (0..u32::from_le_bytes(take(b)?))
        .map(|_| read_type(b))
        .collect::<Result<_, _>>()?;
    let result = read_type(b)?;
    Ok(Signature { params, result })
}

fn read_type(b: &mut &[u8]) -> Result<Type, DecodeError> {
    Ok(match take(b)? {
        [0] => Type::Int,
        [1] => Type::Bool,
        [2] => Type::Fn(Box::new(read_signature(b)?)),
        [other] => return Err(DecodeError::Type(other)),
    })
}

/// Cut the next `N` bytes off the front.
fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], DecodeError> {
    let (head, tail) = bytes.split_first_chunk().ok_or(DecodeError::Length)?;
    *bytes = tail;
    Ok(*head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ty() -> impl Strategy<Value = Type> {
        let leaf = prop_oneof![Just(Type::Int), Just(Type::Bool)];
        leaf.prop_recursive(3, 12, 3, |inner| {
            (proptest::collection::vec(inner.clone(), 0..3), inner)
                .prop_map(|(params, result)| Type::function(params, result))
        })
    }

    fn signature() -> impl Strategy<Value = Signature> {
        (proptest::collection::vec(ty(), 0..3), ty())
            .prop_map(|(params, result)| Signature { params, result })
    }

    fn kind() -> impl Strategy<Value = Kind> {
        prop_oneof![
            any::<i64>().prop_map(Kind::Int),
            signature().prop_map(Kind::Signature),
            (any::<(u32, u32)>(), ty()).prop_map(|((depth, index), ty)| Kind::Param {
                depth,
                index,
                ty
            }),
            proptest::sample::select(vec![
                Kind::Add,
                Kind::Mul,
                Kind::Less,
                Kind::If,
                Kind::Loop,
                Kind::Call,
                Kind::Fn
            ]),
        ]
    }

    fn node() -> impl Strategy<Value = Node> {
        let inputs = proptest::collection::vec(any::<[u8; 32]>().prop_map(Hash), 0..4);
        (kind(), inputs).prop_map(|(kind, inputs)| Node { kind, inputs })
    }

    proptest! {
        #[test]
        fn bytes_give_the_same_node_back(node in node()) {
            prop_assert_eq!(Node::from_bytes(&node.to_bytes()), Ok(node));
        }

        #[test]
        fn a_node_has_only_one_byte_form(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
            if let Ok(node) = Node::from_bytes(&bytes) {
                prop_assert_eq!(node.to_bytes(), bytes);
            }
        }
    }

    #[test]
    fn the_layout_is_fixed() {
        let int = Node::new(Kind::Int(5), []);
        assert_eq!(int.to_bytes(), [1, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0]);

        let add = Node::new(Kind::Add, [Hash([7; 32]), Hash([9; 32])]);
        let mut want = vec![1, 1, 2, 0, 0, 0];
        want.extend([7; 32]);
        want.extend([9; 32]);
        assert_eq!(add.to_bytes(), want);

        let ty = Type::Bool;
        let param = Node::new(
            Kind::Param {
                depth: 1,
                index: 2,
                ty,
            },
            [],
        );
        assert_eq!(
            param.to_bytes(),
            [1, 8, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 1]
        );

        // Fn(Int, Fn() -> Bool) -> Int
        let signature = Signature {
            params: vec![Type::Int, Type::function([], Type::Bool)],
            result: Type::Int,
        };
        let node = Node::new(Kind::Signature(signature), []);
        let want = [1, 9, 0, 0, 0, 0, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 1, 0];
        assert_eq!(node.to_bytes(), want);
    }

    #[test]
    fn bad_bytes_are_rejected() {
        let good = Node::new(Kind::Int(5), []).to_bytes();
        let with = |i: usize, v: u8| {
            let mut bytes = good.clone();
            bytes[i] = v;
            Node::from_bytes(&bytes)
        };
        assert_eq!(with(0, 2), Err(DecodeError::Version(2)));
        assert_eq!(with(1, 200), Err(DecodeError::Kind(200)));
        assert_eq!(with(2, 1), Err(DecodeError::Length));
        assert_eq!(Node::from_bytes(&good[..5]), Err(DecodeError::Length));
        assert_eq!(
            Node::from_bytes(&[good.clone(), vec![0]].concat()),
            Err(DecodeError::Length)
        );
        assert_eq!(Node::from_bytes(&[]), Err(DecodeError::Length));
        let bad_type = [1, 9, 0, 0, 0, 0, 0, 0, 0, 0, 3];
        assert_eq!(Node::from_bytes(&bad_type), Err(DecodeError::Type(3)));
    }
}
