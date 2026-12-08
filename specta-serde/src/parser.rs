#![allow(missing_docs)]

use crate::{Error, inflection::RenameRule};
use std::any::Any;

use specta::datatype::{Attributes, DataType};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConversionType {
    pub type_src: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SerdeContainerAttrs {
    pub rename_serialize: Option<String>,
    pub rename_deserialize: Option<String>,
    pub rename_all_serialize: Option<RenameRule>,
    pub rename_all_deserialize: Option<RenameRule>,
    pub rename_all_fields_serialize: Option<RenameRule>,
    pub rename_all_fields_deserialize: Option<RenameRule>,
    pub tag: Option<String>,
    pub content: Option<String>,
    pub untagged: bool,
    pub default: bool,
    pub transparent: bool,
    pub deny_unknown_fields: bool,
    pub from: Option<ConversionType>,
    pub try_from: Option<ConversionType>,
    pub into: Option<ConversionType>,
    pub resolved_from: Option<DataType>,
    pub resolved_try_from: Option<DataType>,
    pub resolved_into: Option<DataType>,
    pub variant_identifier: bool,
    pub field_identifier: bool,
}

impl SerdeContainerAttrs {
    pub fn from_attributes(attributes: &Attributes) -> Result<Option<Self>, Error> {
        // Rename rules are parsed after the scan, in a fixed order, so the
        // reported error does not depend on the order entries are stored in.
        let mut rename_all = [None::<&String>; 4];
        let attrs = parse_entries(
            attributes,
            "serde:container:",
            |attrs: &mut Self, name, value| {
                match name {
                    "rename_serialize" => attrs.rename_serialize = string(value),
                    "rename_deserialize" => attrs.rename_deserialize = string(value),
                    "rename_all_serialize" => rename_all[0] = value.downcast_ref(),
                    "rename_all_deserialize" => rename_all[1] = value.downcast_ref(),
                    "rename_all_fields_serialize" => rename_all[2] = value.downcast_ref(),
                    "rename_all_fields_deserialize" => rename_all[3] = value.downcast_ref(),
                    "tag" => attrs.tag = string(value),
                    "content" => attrs.content = string(value),
                    "untagged" => attrs.untagged = true,
                    "default" => attrs.default = true,
                    "transparent" => attrs.transparent = true,
                    "deny_unknown_fields" => attrs.deny_unknown_fields = true,
                    "from_type_src" => attrs.from = conversion(value),
                    "try_from_type_src" => attrs.try_from = conversion(value),
                    "into_type_src" => attrs.into = conversion(value),
                    "from_resolved" => attrs.resolved_from = value.downcast_ref().cloned(),
                    "try_from_resolved" => attrs.resolved_try_from = value.downcast_ref().cloned(),
                    "into_resolved" => attrs.resolved_into = value.downcast_ref().cloned(),
                    "variant_identifier" => attrs.variant_identifier = true,
                    "field_identifier" => attrs.field_identifier = true,
                    _ => return false,
                }
                true
            },
        );
        let Some(mut attrs) = attrs else {
            return Ok(None);
        };

        let [
            rename_all_serialize,
            rename_all_deserialize,
            rename_all_fields_serialize,
            rename_all_fields_deserialize,
        ] = rename_all;
        attrs.rename_all_serialize =
            rename_rule("serde:container:rename_all_serialize", rename_all_serialize)?;
        attrs.rename_all_deserialize = rename_rule(
            "serde:container:rename_all_deserialize",
            rename_all_deserialize,
        )?;
        attrs.rename_all_fields_serialize = rename_rule(
            "serde:container:rename_all_fields_serialize",
            rename_all_fields_serialize,
        )?;
        attrs.rename_all_fields_deserialize = rename_rule(
            "serde:container:rename_all_fields_deserialize",
            rename_all_fields_deserialize,
        )?;
        Ok(Some(attrs))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SerdeVariantAttrs {
    pub rename_serialize: Option<String>,
    pub rename_deserialize: Option<String>,
    pub aliases: Vec<String>,
    pub rename_all_serialize: Option<RenameRule>,
    pub rename_all_deserialize: Option<RenameRule>,
    pub skip_serializing: bool,
    pub skip_deserializing: bool,
    pub has_serialize_with: bool,
    pub has_deserialize_with: bool,
    pub has_with: bool,
    pub other: bool,
    pub untagged: bool,
}

impl SerdeVariantAttrs {
    pub fn from_attributes(attributes: &Attributes) -> Result<Option<Self>, Error> {
        let mut rename_all = [None::<&String>; 2];
        let attrs = parse_entries(
            attributes,
            "serde:variant:",
            |attrs: &mut Self, name, value| {
                match name {
                    "rename_serialize" => attrs.rename_serialize = string(value),
                    "rename_deserialize" => attrs.rename_deserialize = string(value),
                    "aliases" => attrs.aliases = strings(value),
                    "rename_all_serialize" => rename_all[0] = value.downcast_ref(),
                    "rename_all_deserialize" => rename_all[1] = value.downcast_ref(),
                    "skip_serializing" => attrs.skip_serializing = true,
                    "skip_deserializing" => attrs.skip_deserializing = true,
                    "has_serialize_with" => attrs.has_serialize_with = true,
                    "has_deserialize_with" => attrs.has_deserialize_with = true,
                    "has_with" => attrs.has_with = true,
                    "other" => attrs.other = true,
                    "untagged" => attrs.untagged = true,
                    _ => return false,
                }
                true
            },
        );
        let Some(mut attrs) = attrs else {
            return Ok(None);
        };

        let [rename_all_serialize, rename_all_deserialize] = rename_all;
        attrs.rename_all_serialize =
            rename_rule("serde:variant:rename_all_serialize", rename_all_serialize)?;
        attrs.rename_all_deserialize = rename_rule(
            "serde:variant:rename_all_deserialize",
            rename_all_deserialize,
        )?;
        Ok(Some(attrs))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SerdeFieldAttrs {
    pub rename_serialize: Option<String>,
    pub rename_deserialize: Option<String>,
    pub aliases: Vec<String>,
    pub default: bool,
    pub flatten: bool,
    pub skip_serializing: bool,
    pub skip_deserializing: bool,
    pub skip_serializing_if: Option<String>,
    pub has_serialize_with: bool,
    pub has_deserialize_with: bool,
    pub has_with: bool,
}

impl SerdeFieldAttrs {
    pub fn from_attributes(attributes: &Attributes) -> Result<Option<Self>, Error> {
        Ok(parse_entries(
            attributes,
            "serde:field:",
            |attrs: &mut Self, name, value| {
                match name {
                    "rename_serialize" => attrs.rename_serialize = string(value),
                    "rename_deserialize" => attrs.rename_deserialize = string(value),
                    "aliases" => attrs.aliases = strings(value),
                    "default" => attrs.default = true,
                    "flatten" => attrs.flatten = true,
                    "skip_serializing" => attrs.skip_serializing = true,
                    "skip_deserializing" => attrs.skip_deserializing = true,
                    "skip_serializing_if" => attrs.skip_serializing_if = string(value),
                    "has_serialize_with" => attrs.has_serialize_with = true,
                    "has_deserialize_with" => attrs.has_deserialize_with = true,
                    "has_with" => attrs.has_with = true,
                    _ => return false,
                }
                true
            },
        ))
    }
}

/// One-flag probes for the questions the validation walk asks most often.
///
/// Building a full `SerdeContainerAttrs`/`SerdeVariantAttrs`/`SerdeFieldAttrs`
/// scans every known key of that kind and clones each rename/alias string it
/// finds, which is wasted work when the caller only needs a boolean. Each
/// probe hashes just the key it is asked about (and nothing at all for a node
/// carrying no attributes).
impl SerdeVariantAttrs {
    /// Whether the variant is serde-skipped, as `(serialize, deserialize)`.
    pub fn skip_flags(attributes: &Attributes) -> (bool, bool) {
        if attributes.is_empty() {
            return (false, false);
        }
        (
            has_attr(attributes, "serde:variant:skip_serializing"),
            has_attr(attributes, "serde:variant:skip_deserializing"),
        )
    }

    /// Whether the variant is `#[serde(untagged)]`.
    pub fn is_untagged(attributes: &Attributes) -> bool {
        has_attr(attributes, "serde:variant:untagged")
    }

    /// Whether the variant is `#[serde(other)]`.
    pub fn is_other(attributes: &Attributes) -> bool {
        has_attr(attributes, "serde:variant:other")
    }

    /// The variant's codec attributes, as `(serialize_with, deserialize_with, with)`.
    pub fn codec_flags(attributes: &Attributes) -> (bool, bool, bool) {
        if attributes.is_empty() {
            return (false, false, false);
        }
        (
            has_attr(attributes, "serde:variant:has_serialize_with"),
            has_attr(attributes, "serde:variant:has_deserialize_with"),
            has_attr(attributes, "serde:variant:has_with"),
        )
    }
}

impl SerdeFieldAttrs {
    /// Whether the field is serde-skipped, as `(serialize, deserialize)`.
    pub fn skip_flags(attributes: &Attributes) -> (bool, bool) {
        if attributes.is_empty() {
            return (false, false);
        }
        (
            has_attr(attributes, "serde:field:skip_serializing"),
            has_attr(attributes, "serde:field:skip_deserializing"),
        )
    }

    /// Whether a missing field takes a value on deserialize, through
    /// `#[serde(default)]` or `#[serde(skip_deserializing)]`.
    pub fn defaults_on_deserialize(attributes: &Attributes) -> bool {
        !attributes.is_empty()
            && (has_attr(attributes, "serde:field:default")
                || has_attr(attributes, "serde:field:skip_deserializing"))
    }

    /// Whether the field is `#[serde(flatten)]`.
    pub fn is_flatten(attributes: &Attributes) -> bool {
        has_attr(attributes, "serde:field:flatten")
    }

    /// Whether the field carries a `skip_serializing_if` condition.
    pub fn has_skip_serializing_if(attributes: &Attributes) -> bool {
        has_attr(attributes, "serde:field:skip_serializing_if")
    }

    /// The field's codec attributes, as `(serialize_with, deserialize_with, with)`.
    pub fn codec_flags(attributes: &Attributes) -> (bool, bool, bool) {
        if attributes.is_empty() {
            return (false, false, false);
        }
        (
            has_attr(attributes, "serde:field:has_serialize_with"),
            has_attr(attributes, "serde:field:has_deserialize_with"),
            has_attr(attributes, "serde:field:has_with"),
        )
    }
}

/// Builds `T` from the entries whose key starts with `prefix`, in one pass.
///
/// `apply` receives the key without the prefix and returns whether it knows
/// it. The result is `None` when no entry is a known key, which is the common
/// case of a node without serde metadata. Scanning the few entries a node
/// carries is much cheaper than probing for every key the parser understands.
fn parse_entries<'a, T: Default>(
    attributes: &'a Attributes,
    prefix: &str,
    mut apply: impl FnMut(&mut T, &str, &'a dyn Any) -> bool,
) -> Option<T> {
    // Most nodes carry no attributes at all; building (and dropping) the
    // parser struct for them costs more than the empty scan it would run.
    if attributes.is_empty() {
        return None;
    }

    let mut attrs = T::default();
    let mut known = false;
    for (key, value) in attributes.iter() {
        if let Some(name) = key.strip_prefix(prefix) {
            known |= apply(&mut attrs, name, value);
        }
    }
    known.then_some(attrs)
}

fn string(value: &dyn Any) -> Option<String> {
    value.downcast_ref::<String>().cloned()
}

fn strings(value: &dyn Any) -> Vec<String> {
    value
        .downcast_ref::<Vec<String>>()
        .cloned()
        .unwrap_or_default()
}

fn conversion(value: &dyn Any) -> Option<ConversionType> {
    string(value).map(|type_src| ConversionType { type_src })
}

fn rename_rule(key: &str, value: Option<&String>) -> Result<Option<RenameRule>, Error> {
    value
        .map(|value| {
            RenameRule::from_str(value)
                .map_err(|_| Error::invalid_rename_rule(key.to_string(), value.clone()))
        })
        .transpose()
}

fn has_attr(attributes: &Attributes, key: &str) -> bool {
    attributes.contains_key(key)
}
