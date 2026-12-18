//! A serde deserializer over UBJSON bytes: values go straight into the
//! caller's types, so reading a booster builds no tree of the document.
//! Typed containers (`$` type, `#` count) hand their element type to each
//! element; texts are borrowed from the input.

use std::fmt;

use serde::de::{self, DeserializeOwned, DeserializeSeed, MapAccess, SeqAccess, Visitor};

/// Deeper nesting is refused (a booster nests about six levels).
const MAX_DEPTH: usize = 64;

#[derive(Debug)]
pub(super) struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl de::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Error(message.to_string())
    }
}

fn fail<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error(format!("ubjson: {}", message.into())))
}

pub(super) fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    let mut reader = Reader {
        bytes,
        at: 0,
        depth: 0,
        pending: None,
    };
    let value = T::deserialize(&mut reader).map_err(|e| e.0)?;
    if reader.at != bytes.len() {
        return Err(format!("ubjson: unexpected bytes at {}", reader.at));
    }
    Ok(value)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    depth: usize,
    /// The marker of the next value when its container typed it.
    pending: Option<u8>,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.bytes.len());
        let Some(end) = end else {
            return fail(format!("ends early at {}", self.at));
        };
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        Ok(self.take(N)?.try_into().unwrap_or([0; N]))
    }

    /// The next value's marker: given by its container, or read.
    fn marker(&mut self) -> Result<u8, Error> {
        match self.pending.take() {
            Some(marker) => Ok(marker),
            None => self.byte(),
        }
    }

    fn integer(&mut self, marker: u8) -> Result<i64, Error> {
        Ok(match marker {
            b'i' => i64::from(i8::from_be_bytes(self.array()?)),
            b'U' => i64::from(self.byte()?),
            b'I' => i64::from(i16::from_be_bytes(self.array()?)),
            b'l' => i64::from(i32::from_be_bytes(self.array()?)),
            b'L' => i64::from_be_bytes(self.array()?),
            other => return fail(format!("unknown marker '{}'", char::from(other))),
        })
    }

    fn length(&mut self) -> Result<usize, Error> {
        let marker = self.byte()?;
        let n = self.integer(marker)?;
        let Ok(n) = usize::try_from(n) else {
            return fail("negative length");
        };
        // Every element takes at least a byte: a count beyond that is broken.
        if n > self.bytes.len() - self.at {
            return fail("count beyond the document");
        }
        Ok(n)
    }

    fn text(&mut self) -> Result<&'a str, Error> {
        let n = self.length()?;
        std::str::from_utf8(self.take(n)?).or_else(|_| fail("text is not UTF-8"))
    }

    /// `$type` and `#count` of an optimized container, if given.
    fn header(&mut self) -> Result<(Option<u8>, Option<usize>), Error> {
        let kind = if self.peek() == Some(b'$') {
            self.at += 1;
            Some(self.byte()?)
        } else {
            None
        };
        let count = if self.peek() == Some(b'#') {
            self.at += 1;
            Some(self.length()?)
        } else if kind.is_some() {
            return fail("a typed container needs a count");
        } else {
            None
        };
        Ok((kind, count))
    }

    fn nested<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        if self.depth >= MAX_DEPTH {
            return fail("nested too deep");
        }
        self.depth += 1;
        let result = read(self);
        self.depth -= 1;
        result
    }
}

impl<'de> de::Deserializer<'de> for &mut Reader<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.marker()? {
            b'Z' => visitor.visit_unit(),
            b'T' => visitor.visit_bool(true),
            b'F' => visitor.visit_bool(false),
            b'd' => visitor.visit_f64(f64::from(f32::from_be_bytes(self.array()?))),
            b'D' => visitor.visit_f64(f64::from_be_bytes(self.array()?)),
            b'S' | b'H' => visitor.visit_borrowed_str(self.text()?),
            b'C' => visitor.visit_string(char::from(self.byte()?).to_string()),
            b'[' => self.nested(|r| {
                let (kind, count) = r.header()?;
                visitor.visit_seq(Items { r, kind, count })
            }),
            b'{' => self.nested(|r| {
                let (kind, count) = r.header()?;
                visitor.visit_map(Fields { r, kind, count })
            }),
            other => visitor.visit_i64(self.integer(other)?),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        let marker = match self.pending {
            Some(marker) => Some(marker),
            None => self.peek(),
        };
        if marker == Some(b'Z') {
            self.marker()?;
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

/// The elements of an array.
struct Items<'r, 'de> {
    r: &'r mut Reader<'de>,
    kind: Option<u8>,
    count: Option<usize>,
}

impl<'de> SeqAccess<'de> for Items<'_, 'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        match &mut self.count {
            Some(0) => return Ok(None),
            Some(n) => *n -= 1,
            None => loop {
                // No-op markers between elements carry nothing.
                match self.r.peek() {
                    Some(b']') => {
                        self.r.at += 1;
                        return Ok(None);
                    }
                    Some(b'N') => self.r.at += 1,
                    _ => break,
                }
            },
        }
        self.r.pending = self.kind;
        seed.deserialize(&mut *self.r).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        self.count
    }
}

/// The fields of an object.
struct Fields<'r, 'de> {
    r: &'r mut Reader<'de>,
    kind: Option<u8>,
    count: Option<usize>,
}

impl<'de> MapAccess<'de> for Fields<'_, 'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        match &mut self.count {
            Some(0) => return Ok(None),
            Some(n) => *n -= 1,
            None if self.r.peek() == Some(b'}') => {
                self.r.at += 1;
                return Ok(None);
            }
            None => {}
        }
        let key = self.r.text()?;
        seed.deserialize(de::value::BorrowedStrDeserializer::<Error>::new(key))
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        self.r.pending = self.kind;
        seed.deserialize(&mut *self.r)
    }

    fn size_hint(&self) -> Option<usize> {
        self.count
    }
}
