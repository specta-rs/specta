use syn::{Result, Type};

use crate::derive::{
    attr::{
        Scope,
        parse::{
            attr_ident, is_attr_skipped, parse_bool_or_true_spanned, parse_specta_attr_list,
            parse_type,
        },
        rustc::{append_doc_attr, parse_deprecated},
        unsupported_specta_attr,
    },
    serde,
};

use super::RustCAttr;

#[derive(Default)]
pub(crate) struct FieldAttr {
    pub r#type: Option<Type>,
    pub inline: bool,
    pub skip: bool,
    pub serde_skip: bool,
    pub serde_newtype_skip_ignored: bool,
    pub optional: bool,
    pub common: RustCAttr,
}

impl FieldAttr {
    /// Decodes a field's `#[specta]`, `#[doc]`, `#[deprecated]`, and `#[serde]`
    /// attributes in a single pass, returning both [`FieldAttr`] and the parsed
    /// serde metadata so `#[serde(...)]` is never parsed twice.
    pub fn from_syn_attrs(
        attrs: &[syn::Attribute],
        skip_attrs: &[String],
    ) -> Result<(Self, Option<serde::FieldAttrs>)> {
        if attrs.is_empty() {
            return Ok((Self::default(), None));
        }

        let mut result = Self::default();
        let mut specta_skip: Option<bool> = None;
        let mut serde_attrs: Option<serde::FieldAttrs> = None;

        for attr in attrs {
            let ident = attr_ident(attr);
            let name = ident.to_string();
            if name == "doc" {
                if !is_attr_skipped(attr, skip_attrs) {
                    append_doc_attr(&mut result.common.doc, attr);
                }
            } else if name == "specta" {
                parse_specta_attr_list(attr, ident, |key, input| {
                    let key_name = key.to_string();
                    let key_span = key.span();
                    if key_name == "type" {
                        let ty = parse_type(key_span, input)?;
                        if result.r#type.is_none() {
                            result.r#type = Some(ty);
                        }
                    } else if key_name == "inline" {
                        result.inline = parse_bool_or_true_spanned(key_span, input)?;
                    } else if key_name == "skip" {
                        specta_skip = Some(parse_bool_or_true_spanned(key_span, input)?);
                    } else if key_name == "optional" || key_name == "default" {
                        result.optional = parse_bool_or_true_spanned(key_span, input)?;
                    } else {
                        return Err(unsupported_specta_attr(Scope::Field, key));
                    }
                    Ok(())
                })?;
            } else if name == "serde" {
                if !is_attr_skipped(attr, skip_attrs) {
                    serde::parse_field_attr(&mut serde_attrs, attr)?;
                }
            } else if name == "deprecated"
                && result.common.deprecated.is_none()
                && !is_attr_skipped(attr, skip_attrs)
            {
                result.common.deprecated = Some(parse_deprecated(attr)?);
            }
        }

        // We generally want `#[serde(...)]` attributes to only be handled by the runtime but,
        // we make an exception for `#[serde(skip)]` because it's usually used on fields
        // that would fail a `T: Type` bound so handling it at runtime would prevent your code
        // from compiling.
        if let Some(ref s) = serde_attrs {
            match specta_skip {
                Some(v) => result.skip = v,
                None => {
                    result.skip = s.skip;
                    result.serde_skip = s.skip;
                }
            }
            result.serde_skip |= s.skip_serializing || s.skip_deserializing;
        } else if let Some(v) = specta_skip {
            result.skip = v;
        }

        Ok((result, serde_attrs))
    }
}
