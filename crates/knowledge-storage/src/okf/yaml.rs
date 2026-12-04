//! Decodes bounded YAML mappings while retaining unknown fields for inspection.

use super::{MAX_YAML_BYTES, Mapping, Value};
use serde::de::{self, DeserializeSeed, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor};
use std::{cell::Cell, fmt};

/// Parses one YAML mapping with string keys and a finite budget for expanded aliases.
pub(super) fn mapping(source: &str) -> Result<Mapping, &'static str> {
    if source.len() > MAX_YAML_BYTES {
        return Err("okf.yaml_too_large");
    }
    let mut documents = serde_yaml::Deserializer::from_str(source);
    let document = documents.next().ok_or("okf.invalid_yaml")?;
    let budget = Cell::new(MAX_YAML_BYTES * 16);
    let value = Decode(&budget)
        .deserialize(document)
        .map_err(|_| "okf.invalid_yaml")?;
    if documents.next().is_some() {
        return Err("okf.invalid_yaml");
    }
    match value {
        Value::Mapping(fields) => Ok(fields),
        _ => Err("okf.frontmatter_not_mapping"),
    }
}

/// A decoder that shares an expansion budget across every visited node.
#[derive(Clone, Copy)]
struct Decode<'a>(&'a Cell<usize>);

impl Decode<'_> {
    /// Charges before retaining a decoded allocation.
    fn charge<E: de::Error>(self, size: usize) -> Result<(), E> {
        let remaining = self
            .0
            .get()
            .checked_sub(size)
            .ok_or_else(|| E::custom("expanded YAML exceeds its budget"))?;
        self.0.set(remaining);
        Ok(())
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
            if !key.is_string() || fields.insert(key, value).is_some() {
                return Err(de::Error::custom(
                    "YAML mapping keys must be unique strings",
                ));
            }
        }
        Ok(Value::Mapping(fields))
    }

    /// Reads an optional YAML tag as inert metadata around its decoded value.
    fn visit_enum<A: EnumAccess<'de>>(self, reader: A) -> Result<Value, A::Error> {
        let (tag, variant) = reader.variant::<String>()?;
        self.charge(tag.len())?;
        let value = variant.newtype_variant_seed(self)?;
        Ok(Value::Tagged(Box::new(serde_yaml::value::TaggedValue {
            tag: serde_yaml::value::Tag::new(tag),
            value,
        })))
    }
}
