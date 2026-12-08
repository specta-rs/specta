use proc_macro2::TokenStream;
use quote::ToTokens;
use syn::Result;
use syn::Type;

use crate::derive::attr::parse::{AttrExtract, Attribute, AttributeValue, parse_attrs};

use super::RustCAttr;

/// The `#[specta(skip_attr = "...")]` names, read before the other attributes.
///
/// A skipped attribute can use syntax the shared metadata parser cannot
/// represent (`#[tracing::instrument(fields(x = %x))]` is the motivating case),
/// so the list has to be known before the full attribute list is decoded. Only
/// the `specta` attributes are parsed here: they use this crate's grammar, which
/// understands every key they can contain.
pub(crate) fn skip_attr_names(attrs: &[syn::Attribute]) -> Result<Vec<String>> {
    let specta = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("specta"))
        .cloned()
        .collect::<Vec<_>>();

    parse_attrs(&specta)?
        .extract_all("specta", "skip_attr")
        .into_iter()
        .map(|attr| attr.parse_string())
        .collect()
}

/// `#[specta(identity(key = "...", version = N))]`.
pub(crate) struct IdentityAttr {
    /// Shared key. Every implementation with this key is one declaration.
    pub key: String,
    /// Which implementation provides the declaration. Not part of the identity.
    pub version: u32,
}

#[derive(Default)]
pub(crate) struct ContainerAttr {
    pub r#type: Option<Type>,
    pub identity: Option<IdentityAttr>,
    pub crate_name: Option<syn::Path>,
    pub inline: bool,
    pub remote: Option<TokenStream>,
    pub collect: Option<bool>,
    pub skip_attrs: Vec<String>,
    pub common: RustCAttr,

    // Struct only (we pass it anyway so enums get nice errors)
    pub transparent: bool,

    // Custom where clause bounds (None = automatic, Some(vec) = custom)
    pub bound: Option<Vec<syn::WherePredicate>>,
}

impl ContainerAttr {
    pub(crate) fn from_attrs(attrs: &mut Vec<Attribute>) -> Result<Self> {
        let mut result = Self {
            common: RustCAttr::from_attrs(attrs)?,
            ..Default::default()
        };

        if let Some(attr) = attrs.extract("specta", "crate") {
            result.crate_name = Some(attr.parse_path()?);
        }

        if let Some(attr) = attrs.extract("specta", "type") {
            result.r#type = Some(attr.parse_type()?);
        }

        if let Some(attr) = attrs.extract("specta", "identity") {
            let value_span = attr.value_span();
            let Some(AttributeValue::Attribute { attr: fields, span }) = attr.value else {
                return Err(syn::Error::new(
                    value_span,
                    "specta: expected `identity(key = \"\", version = N)`",
                ));
            };

            let mut key = None;
            let mut version = 0;
            for field in fields {
                match field.key.to_string().as_str() {
                    "key" => {
                        let value = field.parse_string()?;
                        if value.is_empty() {
                            return Err(syn::Error::new(
                                field.value_span(),
                                "specta: `identity(key = ...)` must not be empty",
                            ));
                        }
                        key = Some(value);
                    }
                    "version" => version = field.parse_u32()?,
                    other => {
                        return Err(syn::Error::new(
                            field.key.span(),
                            format!("specta: unknown `identity` field `{other}`"),
                        ));
                    }
                }
            }

            let Some(key) = key else {
                return Err(syn::Error::new(
                    span,
                    "specta: `identity` requires `key = \"...\"`",
                ));
            };
            result.identity = Some(IdentityAttr { key, version });
        }

        if let Some(attr) = attrs.extract("specta", "inline") {
            result.inline = attr.parse_bool_or_true()?;
        }

        if let Some(attr) = attrs.extract("specta", "remote") {
            let path = attr.parse_path()?;
            // The generated impl appends the derive input's own parameters, so a
            // path that already has arguments produced `Remote<T><T>`.
            if path
                .segments
                .iter()
                .any(|segment| !matches!(segment.arguments, syn::PathArguments::None))
            {
                return Err(syn::Error::new(
                    attr.value_span(),
                    "specta: `remote` must be a path without generic arguments; the derive input's parameters are applied automatically",
                ));
            }
            result.remote = Some(path.to_token_stream());
        }

        if let Some(attr) = attrs.extract("specta", "collect") {
            result.collect = Some(attr.parse_bool_or_true()?);
        }

        for attr in attrs.extract_all("specta", "skip_attr") {
            result.skip_attrs.push(attr.parse_string()?);
        }

        if let Some(attr) = attrs.extract("specta", "transparent") {
            result.transparent = attr.parse_bool_or_true()?;
        } else if let Some(attr) = attrs.extract("serde", "transparent") {
            // We generally want `#[serde(...)]` attributes to only be handled by the runtime but,
            // we make an exception for `#[serde(transparent)]`.
            result.transparent = attr.parse_bool_or_true()?;
        }

        if let Some(attr) = attrs.extract("specta", "bound") {
            let bound_str = attr.parse_string()?;
            if bound_str.is_empty() {
                // Empty string means explicitly no automatic bounds
                result.bound = Some(Vec::new());
            } else {
                // Parse where predicates from string
                let where_clause_str = format!("where {}", bound_str);
                match syn::parse_str::<syn::WhereClause>(&where_clause_str) {
                    Ok(where_clause) => {
                        result.bound = Some(where_clause.predicates.into_iter().collect());
                    }
                    Err(e) => {
                        return Err(syn::Error::new(
                            attr.value_span(),
                            format!("Failed to parse bound attribute: {}", e),
                        ));
                    }
                }
            }
        }

        Ok(result)
    }
}
