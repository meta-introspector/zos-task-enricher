//! A reader for the node shapes `Cbor` writes, so `tile-cas rebuild` can walk
//! the tree it emitted instead of trusting it.
//!
//! Only what the schema uses: definite-length uint/text/bytes/array/map, and
//! tag 42 links (which come back as CID strings).

use crate::Cid;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Uint(u64),
    Text(String),
    Bytes(Vec<u8>),
    Array(Vec<Value>),
    Map(Vec<(String, Value)>),
    Link(String),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_uint(&self) -> Option<u64> {
        match self {
            Value::Uint(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_link(&self) -> Option<&str> {
        match self {
            Value::Link(cid) => Some(cid),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Map(pairs) => Some(pairs),
            _ => None,
        }
    }
}

pub fn parse(bytes: &[u8]) -> Result<Value, String> {
    let mut reader = Reader { bytes, pos: 0 };
    let value = reader.value(0)?;
    Ok(value)
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| format!("truncated CBOR at {} (+{len})", self.pos))?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn arg(&mut self, info: u8) -> Result<u64, String> {
        Ok(match info {
            0..=23 => u64::from(info),
            24 => u64::from(self.byte()?),
            25 => {
                let bytes = self.take(2)?;
                u64::from(u16::from_be_bytes([bytes[0], bytes[1]]))
            }
            26 => {
                let bytes = self.take(4)?;
                u64::from(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            27 => {
                let bytes = self.take(8)?;
                u64::from_be_bytes(bytes.try_into().unwrap())
            }
            other => return Err(format!("unsupported CBOR length form {other}")),
        })
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > 64 {
            return Err("CBOR nested too deeply".to_string());
        }
        let first = self.byte()?;
        let major = first >> 5;
        let info = first & 0x1f;
        match major {
            0 => Ok(Value::Uint(self.arg(info)?)),
            2 => {
                let len = self.arg(info)? as usize;
                Ok(Value::Bytes(self.take(len)?.to_vec()))
            }
            3 => {
                let len = self.arg(info)? as usize;
                let text = self.take(len)?;
                Ok(Value::Text(
                    String::from_utf8(text.to_vec()).map_err(|_| "CBOR text is not UTF-8")?,
                ))
            }
            4 => {
                let len = self.arg(info)? as usize;
                let mut items = Vec::with_capacity(len);
                for _ in 0..len {
                    items.push(self.value(depth + 1)?);
                }
                Ok(Value::Array(items))
            }
            5 => {
                let len = self.arg(info)? as usize;
                let mut pairs = Vec::with_capacity(len);
                for _ in 0..len {
                    let key = match self.value(depth + 1)? {
                        Value::Text(text) => text,
                        other => return Err(format!("map key is not text: {other:?}")),
                    };
                    pairs.push((key, self.value(depth + 1)?));
                }
                Ok(Value::Map(pairs))
            }
            6 => {
                let tag = self.arg(info)?;
                let inner = self.value(depth + 1)?;
                if tag != 42 {
                    return Err(format!("unsupported CBOR tag {tag}"));
                }
                let Value::Bytes(bytes) = inner else {
                    return Err("tag 42 without a byte string".to_string());
                };
                if bytes.first() != Some(&0) {
                    return Err("tag 42 without the identity multibase prefix".to_string());
                }
                let (cid, _) = Cid::from_bytes(&bytes[1..]).map_err(|error| error.to_string())?;
                Ok(Value::Link(cid.to_string()))
            }
            other => Err(format!("unsupported CBOR major type {other}")),
        }
    }
}

/// Every block in a CAR, as `(cid, bytes)`. Walking these is how `rebuild`
/// checks that each name really is the hash of what it holds.
pub fn car_blocks(car: &[u8]) -> Result<Vec<(Cid, Vec<u8>)>, String> {
    let mut pos = 0usize;
    let header = read_varint(car, &mut pos)?;
    pos += header as usize;
    let mut out = Vec::new();
    while pos < car.len() {
        let len = read_varint(car, &mut pos)? as usize;
        let start = pos;
        let end = start
            .checked_add(len)
            .filter(|end| *end <= car.len())
            .ok_or("CAR block overruns the archive")?;
        let (cid, used) = Cid::from_bytes(&car[start..end]).map_err(|error| error.to_string())?;
        out.push((cid, car[start + used..end].to_vec()));
        pos = end;
    }
    Ok(out)
}

fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        let byte = *bytes.get(*pos).ok_or("truncated CAR varint")?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 63 {
            return Err("CAR varint too long".to_string());
        }
    }
}

/// The CAR's header tells a reader which root to start at, without the caller
/// having to be told out of band.
pub fn car_roots(car: &[u8]) -> Result<Vec<String>, String> {
    let mut reader = Reader { bytes: car, pos: 0 };
    // varint header length
    let mut len: u64 = 0;
    let mut shift = 0;
    loop {
        let byte = reader.byte()?;
        len |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 63 {
            return Err("varint too long".to_string());
        }
    }
    let header = reader.take(len as usize)?;
    let value = parse(header)?;
    let roots = value
        .get("roots")
        .and_then(Value::as_array)
        .ok_or("CAR header has no roots")?;
    roots
        .iter()
        .map(|root| {
            root.as_link()
                .map(str::to_string)
                .ok_or_else(|| "root is not a link".to_string())
        })
        .collect()
}
