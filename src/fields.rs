//! Small protobuf writer/reader for the unsigned integers and byte strings
//! used on the control channel. Unrecognized wire types are skipped by Prost.
use anyhow::Result;
use prost::encoding::{
    WireType, decode_key, decode_length_delimiter, decode_varint, encode_key, encode_varint,
    skip_field,
};

#[derive(Default)]
pub struct Message(pub Vec<u8>);

impl Message {
    pub fn number(self, tag: u32, value: u32) -> Self {
        if value == 0 {
            self
        } else {
            self.explicit(tag, value.into())
        }
    }

    pub fn explicit(mut self, tag: u32, value: u64) -> Self {
        encode_key(tag, WireType::Varint, &mut self.0);
        encode_varint(value, &mut self.0);
        self
    }

    pub fn bytes(mut self, tag: u32, data: &[u8]) -> Self {
        encode_key(tag, WireType::LengthDelimited, &mut self.0);
        encode_varint(data.len() as u64, &mut self.0);
        self.0.extend(data);
        self
    }

    pub fn nested(self, tag: u32, other: Self) -> Self {
        self.bytes(tag, &other.0)
    }
}

#[derive(Clone, Copy)]
pub enum Field<'a> {
    Number(u32, u64),
    Float(u32, f32),
    Bytes(u32, &'a [u8]),
}

pub struct Fields<'a>(pub Vec<Field<'a>>);

impl<'a> Fields<'a> {
    pub fn parse(mut data: &'a [u8]) -> Result<Self> {
        let mut fields = Vec::new();
        while !data.is_empty() {
            let (tag, ty) = decode_key(&mut data)?;
            match ty {
                WireType::Varint => fields.push(Field::Number(tag, decode_varint(&mut data)?)),
                WireType::ThirtyTwoBit => {
                    let (raw, rest) = data
                        .split_at_checked(4)
                        .ok_or_else(|| anyhow::anyhow!("Truncated float"))?;
                    fields.push(Field::Float(tag, f32::from_le_bytes(raw.try_into()?)));
                    data = rest;
                }
                WireType::LengthDelimited => {
                    let len = decode_length_delimiter(&mut data)?;
                    let (value, rest) = data
                        .split_at_checked(len)
                        .ok_or_else(|| anyhow::anyhow!("Truncated G2 message"))?;
                    fields.push(Field::Bytes(tag, value));
                    data = rest;
                }
                _ => skip_field(ty, tag, &mut data, Default::default())?,
            }
        }
        Ok(Self(fields))
    }

    pub fn float(&self, tag: u32) -> Option<f32> {
        self.0.iter().find_map(|field| match *field {
            Field::Float(t, value) if t == tag => Some(value),
            _ => None,
        })
    }

    pub fn number(&self, tag: u32) -> Option<u64> {
        self.0.iter().find_map(|field| match *field {
            Field::Number(t, n) if t == tag => Some(n),
            _ => None,
        })
    }

    pub fn text(&self, tag: u32) -> Option<&'a str> {
        self.0.iter().find_map(|field| match *field {
            Field::Bytes(t, b) if t == tag => std::str::from_utf8(b).ok(),
            _ => None,
        })
    }
    pub fn child(&self, tag: u32) -> Result<Option<Self>> {
        self.0
            .iter()
            .find_map(|field| match *field {
                Field::Bytes(t, b) if t == tag => Some(Self::parse(b)),
                _ => None,
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncated_protobuf_cannot_be_acknowledged() {
        for message in [&[0x10, 0x80][..], &[0x1a, 4, 8, 1], &[0]] {
            assert!(Fields::parse(message).is_err());
        }
    }
}
