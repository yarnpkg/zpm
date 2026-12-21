use std::fmt;

use rkyv::Archive;
use zpm_utils::{Path, RawPath};
use serde::{de::{self, Visitor}, ser::{SerializeMap, SerializeSeq}, Deserialize, Deserializer, Serialize, Serializer};

/// The value of the `exports` and `imports` fields, which Node.js
/// resolves with the same grammar: a target path, `null` (excluded),
/// an object of subpaths or conditions, or an array of fallbacks,
/// nested arbitrarily.
#[derive(Clone, Debug, PartialEq, Eq, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(serialize_bounds(__S: rkyv::ser::Writer + rkyv::ser::Allocator, <__S as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))]
#[rkyv(deserialize_bounds(<__D as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source))]
#[rkyv(bytecheck(bounds(__C: rkyv::validation::ArchiveContext, <__C as rkyv::rancor::Fallible>::Error: rkyv::rancor::Source)))]
pub enum ConditionalTargetField {
    Null,
    Path(RawPath),
    Map(#[rkyv(omit_bounds)] Vec<(String, ConditionalTargetField)>),
    Array(#[rkyv(omit_bounds)] Vec<ConditionalTargetField>),
}

impl<'a> ConditionalTargetField {
    pub fn paths(&'a self) -> impl Iterator<Item = &'a RawPath> {
        ConditionalTargetFieldPathIter::new(self)
    }
}

impl<'de> Deserialize<'de> for ConditionalTargetField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error> where D: Deserializer<'de> {
        deserializer.deserialize_any(ConditionalTargetFieldVisitor {})
    }
}

impl Serialize for ConditionalTargetField {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error> where S: Serializer {
        match self {
            ConditionalTargetField::Null => {
                serializer.serialize_none()
            },

            ConditionalTargetField::Path(raw_path) => {
                serializer.serialize_str(&raw_path.raw)
            },

            ConditionalTargetField::Map(entries) => {
                let mut map
                    = serializer.serialize_map(Some(entries.len()))?;

                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }

                map.end()
            },

            ConditionalTargetField::Array(entries) => {
                let mut seq
                    = serializer.serialize_seq(Some(entries.len()))?;

                for value in entries {
                    seq.serialize_element(value)?;
                }

                seq.end()
            },
        }
    }
}

struct ConditionalTargetFieldVisitor {
}

impl<'de> Visitor<'de> for ConditionalTargetFieldVisitor {
    type Value = ConditionalTargetField;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "null, a string, an array, or an object")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> where E: de::Error {
        Ok(ConditionalTargetField::Null)
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> where E: de::Error {
        let path = Path::try_from(value)
            .map_err(|err| de::Error::custom(err))?;

        Ok(ConditionalTargetField::Path(RawPath {path, raw: value.to_string()}))
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error> where A: de::SeqAccess<'de> {
        let mut entries = vec![];

        while let Some(value) = seq.next_element::<ConditionalTargetField>()? {
            entries.push(value);
        }

        Ok(ConditionalTargetField::Array(entries))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error> where A: de::MapAccess<'de> {
        let mut entries = vec![];

        while let Some(key) = map.next_key::<String>()? {
            entries.push((key, map.next_value::<ConditionalTargetField>()?));
        }

        Ok(ConditionalTargetField::Map(entries))
    }
}

pub struct ConditionalTargetFieldPathIter<'a> {
    stack: Vec<&'a ConditionalTargetField>,
}

impl<'a> ConditionalTargetFieldPathIter<'a> {
    fn new(root: &'a ConditionalTargetField) -> Self {
        ConditionalTargetFieldPathIter {
            stack: vec![root],
        }
    }
}

impl<'a> Iterator for ConditionalTargetFieldPathIter<'a> {
    type Item = &'a RawPath;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(current) = self.stack.pop() {
            match current {
                ConditionalTargetField::Null => {
                    continue;
                },

                ConditionalTargetField::Path(path) => {
                    return Some(path);
                },

                ConditionalTargetField::Map(entries) => {
                    for (_, child) in entries.iter().rev() {
                        self.stack.push(child);
                    }
                },

                ConditionalTargetField::Array(entries) => {
                    for child in entries.iter().rev() {
                        self.stack.push(child);
                    }
                },
            }
        }

        None
    }
}
