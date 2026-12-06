//! Writing a model back with the keys Withings sent, in the order it sent
//! them.
//!
//! A derived `Serialize` writes the struct's fields in declaration order and
//! then the flattened `extra` map, so a parsed item would come out
//! reordered, with `null` for every absent optional field. The `wire_model!`
//! macro instead records the order of the keys while deserializing
//! ([`deserialize_ordered`]) and writes them back in that order
//! ([`serialize_ordered`]). This does not depend on serde_json's
//! `preserve_order` feature: the order is a list kept next to the fields.

use std::fmt;
use std::marker::PhantomData;

use serde::de::value::{MapAccessDeserializer, StringDeserializer};
use serde::de::{DeserializeSeed, IntoDeserializer, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serializer};
use serde_json::{Map, Value};

/// The keys of a parsed object, in the order they arrived, each once.
///
/// It is not part of a model's value: two models with the same fields are
/// equal whatever order they were parsed in.
#[derive(Clone, Default)]
pub(crate) struct KeyOrder(Vec<Box<str>>);

impl PartialEq for KeyOrder {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl fmt::Debug for KeyOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(&self.0).finish()
    }
}

/// Deserializes `W` (a plain derived struct) from a map and records the
/// order of its keys. Errors keep their position for `serde_path_to_error`,
/// because the keys pass through the deserializer's own `MapAccess`.
pub(crate) fn deserialize_ordered<'de, D, W>(
    deserializer: D,
    expecting: &'static str,
) -> Result<(W, KeyOrder), D::Error>
where
    D: Deserializer<'de>,
    W: Deserialize<'de>,
{
    struct OrderedVisitor<W> {
        expecting: &'static str,
        wire: PhantomData<W>,
    }

    impl<'de, W: Deserialize<'de>> Visitor<'de> for OrderedVisitor<W> {
        type Value = (W, KeyOrder);

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.expecting)
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            let mut keys = Vec::new();
            let wire = W::deserialize(MapAccessDeserializer::new(Recording {
                inner: map,
                keys: &mut keys,
            }))?;
            Ok((wire, KeyOrder(keys)))
        }
    }

    deserializer.deserialize_map(OrderedVisitor {
        expecting,
        wire: PhantomData,
    })
}

/// A `MapAccess` that passes everything through and notes each key.
struct Recording<'k, A> {
    inner: A,
    keys: &'k mut Vec<Box<str>>,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for Recording<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let Some(key) = self.inner.next_key::<String>()? else {
            return Ok(None);
        };
        if !self.keys.iter().any(|known| **known == *key) {
            self.keys.push(key.as_str().into());
        }
        let key: StringDeserializer<A::Error> = key.into_deserializer();
        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        self.inner.next_value_seed(seed)
    }

    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

/// Writes a model: first the keys in `order` (a known field whose key was
/// sent is written even if it is now `None`, as `null`), then known fields
/// that were not sent and are set, then `extra` keys that were not sent.
pub(crate) fn serialize_ordered<S: Serializer>(
    serializer: S,
    order: &KeyOrder,
    known: &[(&'static str, Value)],
    extra: &Map<String, Value>,
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(None)?;
    for key in &order.0 {
        let key: &str = key;
        if let Some((_, value)) = known.iter().find(|(name, _)| *name == key) {
            map.serialize_entry(key, value)?;
        } else if let Some(value) = extra.get(key) {
            map.serialize_entry(key, value)?;
        }
    }
    let sent = |key: &str| order.0.iter().any(|k| **k == *key);
    for (name, value) in known {
        if !sent(name) && !value.is_null() {
            map.serialize_entry(name, value)?;
        }
    }
    for (key, value) in extra {
        if !sent(key) {
            map.serialize_entry(key, value)?;
        }
    }
    map.end()
}

/// A field's value as JSON, for [`serialize_ordered`].
pub(crate) fn field_value<T: serde::Serialize, E: serde::ser::Error>(
    value: &T,
) -> Result<Value, E> {
    serde_json::to_value(value).map_err(E::custom)
}
