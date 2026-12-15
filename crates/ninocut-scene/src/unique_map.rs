//! Serde helper that rejects duplicate JSON map keys.
//!
//! `serde_json` silently keeps the last value when a JSON object repeats a
//! key. Scene node IDs are keys, so duplicate IDs must be rejected explicitly.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::marker::PhantomData;

use serde::de::{Deserializer, Error as DeError, MapAccess, Visitor};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

pub(crate) fn serialize<K, V, S>(map: &BTreeMap<K, V>, serializer: S) -> Result<S::Ok, S::Error>
where
    K: Serialize,
    V: Serialize,
    S: Serializer,
{
    map.serialize(serializer)
}

pub(crate) fn deserialize<'de, K, V, D>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error>
where
    K: Deserialize<'de> + Ord + Display,
    V: Deserialize<'de>,
    D: Deserializer<'de>,
{
    struct UniqueMapVisitor<K, V>(PhantomData<(K, V)>);

    impl<'de, K, V> Visitor<'de> for UniqueMapVisitor<K, V>
    where
        K: Deserialize<'de> + Ord + Display,
        V: Deserialize<'de>,
    {
        type Value = BTreeMap<K, V>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a map with unique keys")
        }

        fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut map = BTreeMap::new();
            while let Some((key, value)) = access.next_entry::<K, V>()? {
                if map.contains_key(&key) {
                    return Err(A::Error::custom(format!("duplicate key `{key}`")));
                }
                map.insert(key, value);
            }
            Ok(map)
        }
    }

    deserializer.deserialize_map(UniqueMapVisitor::<K, V>(PhantomData))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Serialize};

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Wrapper {
        #[serde(with = "super")]
        map: BTreeMap<String, u32>,
    }

    #[test]
    fn rejects_duplicate_json_keys() {
        let error = serde_json::from_str::<Wrapper>(r#"{"map":{"a":1,"a":2}}"#).unwrap_err();
        assert!(error.to_string().contains("duplicate key"));
    }

    #[test]
    fn accepts_unique_keys_and_serializes() {
        let value: Wrapper = serde_json::from_str(r#"{"map":{"b":2,"a":1}}"#).unwrap();
        assert_eq!(value.map.get("a"), Some(&1));
        let json = serde_json::to_string(&value).unwrap();
        assert_eq!(json, r#"{"map":{"a":1,"b":2}}"#);
    }
}