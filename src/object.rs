//! The kinds of objects that PDF files consist of.

use std::collections::BTreeMap;
use std::sync::Arc;

/// Names an indirect object, by its number and generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Ref {
    /// The number of the object.
    pub number: u32,
    /// Counts how often the number was reused.
    pub generation: u16,
}

/// A PDF object.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Object {
    /// Nothing. Objects that do not exist are the same.
    #[default]
    Null,
    /// True or false.
    Bool(bool),
    /// A whole number.
    Integer(i64),
    /// Any other number.
    Real(f64),
    /// Text or bytes. [`text_string`](crate::text_string) reads the text.
    String(Vec<u8>),
    /// A name, without the slash. If it is not UTF-8, each byte is a character.
    Name(String),
    /// A list.
    Array(Vec<Object>),
    /// A table.
    Dict(Dict),
    /// Data with a dictionary that describes it.
    Stream(Stream),
    /// Stands for another object, see [`Pdf::resolve`](crate::Pdf::resolve).
    Ref(Ref),
}

impl Object {
    /// The value of a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Object::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// The value of a whole number. Some files write them with a point.
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Object::Integer(value) => Some(*value),
            Object::Real(value) => Some(*value as i64),
            _ => None,
        }
    }

    /// The value of any number.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Object::Integer(value) => Some(*value as f64),
            Object::Real(value) => Some(*value),
            _ => None,
        }
    }

    /// The bytes of a string.
    pub fn as_string(&self) -> Option<&[u8]> {
        match self {
            Object::String(value) => Some(value),
            _ => None,
        }
    }

    /// A name, without the slash.
    pub fn as_name(&self) -> Option<&str> {
        match self {
            Object::Name(value) => Some(value),
            _ => None,
        }
    }

    /// The objects in an array.
    pub fn as_array(&self) -> Option<&[Object]> {
        match self {
            Object::Array(value) => Some(value),
            _ => None,
        }
    }

    /// A dictionary, also that of a stream.
    pub fn as_dict(&self) -> Option<&Dict> {
        match self {
            Object::Dict(value) => Some(value),
            Object::Stream(value) => Some(&value.dict),
            _ => None,
        }
    }

    /// A stream.
    pub fn as_stream(&self) -> Option<&Stream> {
        match self {
            Object::Stream(value) => Some(value),
            _ => None,
        }
    }

    /// What a reference refers to.
    pub fn as_ref(&self) -> Option<Ref> {
        match self {
            Object::Ref(value) => Some(*value),
            _ => None,
        }
    }
}

/// A table of objects with names.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Dict(pub(crate) BTreeMap<String, Object>);

impl Dict {
    /// The object with a name as it is in the file, which can be a reference.
    /// It is [`Object::Null`] if there is none.
    ///
    /// [`Pdf::get`](crate::Pdf::get) follows references.
    pub fn get(&self, key: &str) -> &Object {
        self.0.get(key).unwrap_or(&Object::Null)
    }

    /// Whether there is an object with this name.
    pub fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// All names and their objects, sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Object)> {
        self.0.iter().map(|(key, value)| (&key[..], value))
    }

    /// Whether the entry `Type` is a certain name.
    pub(crate) fn is_type(&self, name: &str) -> bool {
        self.get("Type").as_name() == Some(name)
    }
}

/// Data with a dictionary that describes it.
///
/// [`Pdf::stream_data`](crate::Pdf::stream_data) returns the data.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    /// Describes the data.
    pub dict: Dict,
    pub(crate) source: Source,
}

/// Where the data of a stream is.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    /// In the file, between two places. It is encrypted for the object if there is one.
    File { start: usize, end: usize, id: Option<Ref> },
    /// Taken out of the contents of a page, for images.
    Inline(Arc<[u8]>),
}
