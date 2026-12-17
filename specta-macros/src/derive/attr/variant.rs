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
pub(crate) struct VariantAttr {
    pub r#type: Option<Type>,
    pub skip: bool,
    pub inline: bool,
    pub common: RustCAttr,
}

impl VariantAttr {
    /// Decodes a variant's `#[specta]`, `#[doc]`, `#[deprecated]`, and `#[serde]`
    /// attributes in a single pass.
    pub fn from_syn_attrs(
        attrs: &[syn::Attribute],
        skip_attrs: &[String],
    ) -> Result<(Self, Option<serde::VariantAttrs>)> {
        if attrs.is_empty() {
            return Ok((Self::default(), None));
        }

        let mut result = Self::default();
        let mut specta_skip: Option<bool> = None;
        let mut serde_attrs: Option<serde::VariantAttrs> = None;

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
                    if key_name == "skip" {
                        specta_skip = Some(parse_bool_or_true_spanned(key_span, input)?);
                    } else if key_name == "inline" {
                        result.inline = parse_bool_or_true_spanned(key_span, input)?;
                    } else if key_name == "type" || key_name == "r#type" {
                        let ty = parse_type(key_span, input)?;
                        if result.r#type.is_none() {
                            result.r#type = Some(ty);
                        }
                    } else {
                        return Err(unsupported_specta_attr(Scope::Variant, key));
                    }
                    Ok(())
                })?;
            } else if name == "serde" {
                if !is_attr_skipped(attr, skip_attrs) {
                    serde::parse_variant_attr(&mut serde_attrs, attr)?;
                }
            } else if name == "deprecated"
                && result.common.deprecated.is_none()
                && !is_attr_skipped(attr, skip_attrs)
            {
                result.common.deprecated = Some(parse_deprecated(attr)?);
            }
        }

        // We generally want `#[serde(...)]` attributes to only be handled by the runtime but,
        // we make an exception for `#[serde(skip)]` because it's usually used on variants
        // whose fields would fail a `T: Type` bound so handling it at runtime would prevent
        // your code from compiling.
        result.skip = match specta_skip {
            Some(v) => v,
            None => serde_attrs.as_ref().is_some_and(|s| s.skip),
        };

        Ok((result, serde_attrs))
    }
}
