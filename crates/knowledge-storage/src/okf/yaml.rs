//! Decodes bounded YAML mappings while retaining unknown fields for inspection.

use super::{Convention, MAX_YAML_BYTES, Mapping, Value};
use serde::de::{self, DeserializeSeed, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor};
use std::{cell::Cell, fmt};

/// Parses one YAML mapping with unique string keys and a finite alias budget.
/// OKF 0.3 (`Convention::V0_3`) also rejects custom YAML tags and distinguishes non-string keys.
pub(super) fn mapping(source: &str, convention: Convention) -> Result<Mapping, &'static str> {
    if source.len() > MAX_YAML_BYTES {
        return Err("okf.yaml_too_large");
    }
    let mut documents = serde_yaml::Deserializer::from_str(source);
    let document = documents.next().ok_or("okf.invalid_yaml")?;
    let budget = Cell::new(MAX_YAML_BYTES * 16);
    let error = Cell::new(None);
    let value = Decode {
        budget: &budget,
        error: &error,
        convention,
    }
    .deserialize(document)
    .map_err(|_| error.get().unwrap_or("okf.invalid_yaml"))?;
    if documents.next().is_some() {
        return Err("okf.invalid_yaml");
    }
    match value {
        Value::Mapping(fields) => Ok(fields),
        _ => Err("okf.frontmatter_not_mapping"),
    }
}

/// A decoder that shares an expansion budget and first typed error across every visited node.
#[derive(Clone, Copy)]
struct Decode<'a> {
    budget: &'a Cell<usize>,
    error: &'a Cell<Option<&'static str>>,
    convention: Convention,
}

impl Decode<'_> {
    /// Charges before retaining a decoded allocation.
    fn charge<E: de::Error>(self, size: usize) -> Result<(), E> {
        let Some(remaining) = self.budget.get().checked_sub(size) else {
            return Err(match self.convention {
                Convention::V0_3 => self.fail(
                    "okf.yaml_expansion_limit",
                    "expanded YAML exceeds the reader safety limit",
                ),
                Convention::V0_2 => E::custom("expanded YAML exceeds its budget"),
            });
        };
        self.budget.set(remaining);
        Ok(())
    }

    /// Records the first typed YAML grammar error without exposing input text.
    fn fail<E: de::Error>(self, code: &'static str, message: &'static str) -> E {
        if self.error.get().is_none() {
            self.error.set(Some(code));
        }
        E::custom(message)
    }
}

impl<'de> DeserializeSeed<'de> for Decode<'_> {
    type Value = Value;

    /// Charges for one YAML node before asking Serde to visit it.
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        self.charge(128)?;
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Decode<'_> {
    type Value = Value;

    /// Describes the expected YAML node for decoder errors.
    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a bounded YAML value")
    }

    /// Retains a YAML null.
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    /// Retains a YAML boolean.
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    /// Retains a YAML signed integer.
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    /// Retains a YAML unsigned integer.
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    /// Retains a YAML floating point number.
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    /// Charges and copies a decoded string.
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        self.charge(value.len())?;
        Ok(Value::String(value.to_owned()))
    }

    /// Retains a sequence with the shared recursive budget.
    fn visit_seq<A: SeqAccess<'de>>(self, mut reader: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = reader.next_element_seed(self)? {
            values.push(value);
        }
        Ok(Value::Sequence(values))
    }

    /// Retains a mapping and rejects duplicate keys or non-string keys.
    fn visit_map<A: MapAccess<'de>>(self, mut reader: A) -> Result<Value, A::Error> {
        let mut fields = Mapping::new();
        while let Some((key, value)) = reader.next_entry_seed(self, self)? {
            if !key.is_string() {
                return match self.convention {
                    Convention::V0_3 => {
                        Err(self.fail("okf.non_string_key", "YAML mapping keys must be strings"))
                    }
                    Convention::V0_2 => Err(de::Error::custom(
                        "YAML mapping keys must be unique strings",
                    )),
                };
            }
            if fields.insert(key, value).is_some() {
                return Err(de::Error::custom("YAML mapping keys must be unique"));
            }
        }
        Ok(Value::Mapping(fields))
    }

    /// Rejects custom YAML tags in OKF 0.3 while preserving inert tagged metadata in OKF 0.2.
    fn visit_enum<A: EnumAccess<'de>>(self, reader: A) -> Result<Value, A::Error> {
        let (tag, variant) = reader.variant::<String>()?;
        if self.convention == Convention::V0_3 {
            return Err(self.fail("okf.custom_yaml_tag", "OKF YAML must not use custom tags"));
        }
        self.charge(tag.len())?;
        let value = variant.newtype_variant_seed(self)?;
        Ok(Value::Tagged(Box::new(serde_yaml::value::TaggedValue {
            tag: serde_yaml::value::Tag::new(tag),
            value,
        })))
    }
}
