//! For tests: which arguments a host command reads (`host_api.rs`'s `args`),
//! without running it. While a probe is on, `args` records the fields of the
//! struct it was asked for and fails, so the command stops there.
//!
//! It asks serde itself: a derived `Deserialize` names its fields to the
//! deserializer, and reads an `Option` field with `deserialize_option`.

use std::cell::RefCell;

use serde::de::value::Error;
use serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, Error as _, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::forward_to_deserialize_any;

/// One argument as the command reads it.
#[derive(Debug, Clone, Default)]
pub struct Arg {
    pub name: String,
    pub optional: bool,
    /// The fields of the struct in it (or of its items, for a list). Empty
    /// for anything else, an enum too.
    pub fields: Vec<String>,
}

thread_local! {
    static FOUND: RefCell<Option<Vec<Arg>>> = const { RefCell::new(None) };
}

/// Run `f` with the probe on: the arguments it asked for.
pub fn arguments_read(f: impl FnOnce()) -> Vec<Arg> {
    FOUND.with(|p| *p.borrow_mut() = Some(Vec::new()));
    f();
    FOUND.with(|p| p.borrow_mut().take()).unwrap_or_default()
}

/// Called by `args`: whether a probe is on, and so the command must stop.
pub fn record<T: DeserializeOwned>() -> bool {
    if FOUND.with(|p| p.borrow().is_none()) {
        return false;
    }
    let mut names: Vec<String> = Vec::new();
    let _ = T::deserialize(Fields(&mut names));
    let found = names
        .into_iter()
        .map(|name| {
            let mut arg = Arg { name: name.clone(), ..Default::default() };
            let _ = T::deserialize(OneField { name, arg: &mut arg });
            arg
        })
        .collect();
    FOUND.with(|p| *p.borrow_mut() = Some(found));
    true
}

fn stop<T>() -> Result<T, Error> {
    Err(Error::custom("probe"))
}

/// Notes a struct's field names, and stops.
struct Fields<'a>(&'a mut Vec<String>);

impl<'de> Deserializer<'de> for Fields<'_> {
    type Error = Error;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        stop()
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Error> {
        *self.0 = fields.iter().map(|f| f.to_string()).collect();
        stop()
    }
    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
}

/// Gives a struct the one field `name`, to see how it reads it.
struct OneField<'a> {
    name: String,
    arg: &'a mut Arg,
}

impl<'de> Deserializer<'de> for OneField<'_> {
    type Error = Error;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_map(self)
    }
    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> MapAccess<'de> for OneField<'_> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Error> {
        seed.deserialize(self.name.clone().into_deserializer()).map(Some)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        seed.deserialize(FieldValue(self.arg))
    }
}

/// Notes what a field's type asks for, and stops.
struct FieldValue<'a>(&'a mut Arg);

impl<'de> Deserializer<'de> for FieldValue<'_> {
    type Error = Error;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        stop()
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.0.optional = true;
        visitor.visit_some(self)
    }
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_seq(Items(self.0))
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        Fields(&mut self.0.fields).deserialize_struct(name, fields, visitor)
    }
    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit
        unit_struct newtype_struct tuple tuple_struct map enum identifier ignored_any
    }
}

struct Items<'a>(&'a mut Arg);

impl<'de> SeqAccess<'de> for Items<'_> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Error> {
        // An optional item says nothing about the argument itself.
        let mut item = Arg::default();
        let r = seed.deserialize(FieldValue(&mut item)).map(Some);
        self.0.fields = item.fields;
        r
    }
}

#[test]
fn the_probe_sees_names_optionality_and_nested_fields() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    struct Inner {
        root_path: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    struct Outer {
        pty_id: String,
        max_files: Option<usize>,
        params: Inner,
        list: Vec<Inner>,
        raw: serde_json::Value,
    }
    assert!(!record::<Outer>(), "off unless asked");
    let found = arguments_read(|| assert!(record::<Outer>()));
    let seen: Vec<_> = found.iter().map(|a| (a.name.as_str(), a.optional, a.fields.join(","))).collect();
    assert_eq!(
        seen,
        [
            ("ptyId", false, String::new()),
            ("maxFiles", true, String::new()),
            ("params", false, "rootPath".into()),
            ("list", false, "rootPath".into()),
            ("raw", false, String::new()),
        ]
    );
}
