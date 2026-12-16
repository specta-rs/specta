use proc_macro2::TokenStream;
use quote::ToTokens;
use syn::{Ident, Result, Token, Type, ext::IdentExt, spanned::Spanned, token::Paren};

use crate::derive::{
    attr::{
        Scope,
        parse::{
            parse_bool_or_true_spanned, parse_path, parse_specta_attrs, parse_string, parse_type,
            parse_u32,
        },
        unsupported_specta_attr,
    },
    serde,
};

use super::RustCAttr;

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

    /// Parsed `#[serde(...)]` container attributes (decoded once and reused everywhere).
    pub serde: Option<serde::ContainerAttrs>,
}

impl ContainerAttr {
    /// Decodes all container-level `#[specta]`, `#[doc]`, `#[deprecated]`, and `#[serde]`
    /// attributes in a single pass with no intermediate attribute AST or cloning.
    pub(crate) fn from_syn_attrs(attrs: &[syn::Attribute]) -> Result<Self> {
        let mut result = Self::default();
        let mut specta_transparent: Option<bool> = None;

        // First decode every `#[specta(...)]` attribute so `skip_attrs` is
        // complete before touching `doc`, `deprecated`, or `serde`. A skipped
        // attribute can use syntax other metadata parsers cannot represent
        // (`#[tracing::instrument(fields(x = %x))]` is the motivating case),
        // so the skip list has to be known first. Only `#[specta(...)]`
        // attributes are parsed here: they use this crate's grammar, which
        // understands every key they can contain.
        parse_specta_attrs(attrs, |key, input| {
            let key_span = key.span();
            if key == "crate" {
                let (path, _) = parse_path(key_span, input)?;
                result.crate_name = Some(path);
            } else if key == "type" {
                result.r#type = Some(parse_type(key_span, input)?);
            } else if key == "identity" {
                if !input.peek(Paren) {
                    let span = if input.peek(Token![=]) {
                        let _ = input.parse::<Token![=]>();
                        input
                            .parse::<syn::Expr>()
                            .map(|e| e.span())
                            .unwrap_or(key_span)
                    } else {
                        key_span
                    };
                    return Err(syn::Error::new(
                        span,
                        "specta: expected `identity(key = \"\", version = N)`",
                    ));
                }

                let content;
                syn::parenthesized!(content in input);
                let mut id_key: Option<String> = None;
                let mut version: u32 = 0;

                while !content.is_empty() {
                    if !content.peek(Ident::peek_any) {
                        return Err(syn::Error::new(
                            content.span(),
                            "specta: unsupported attribute syntax",
                        ));
                    }
                    let field = content.call(Ident::parse_any)?;
                    if field == "key" {
                        let (value, val_span) = parse_string(field.span(), &content)?;
                        if value.is_empty() {
                            return Err(syn::Error::new(
                                val_span,
                                "specta: `identity(key = ...)` must not be empty",
                            ));
                        }
                        id_key = Some(value);
                    } else if field == "version" {
                        version = parse_u32(field.span(), &content)?;
                    } else {
                        return Err(syn::Error::new(
                            field.span(),
                            format!("specta: unknown `identity` field `{field}`"),
                        ));
                    }
                    if content.peek(Token![,]) {
                        content.parse::<Token![,]>()?;
                    } else if !content.is_empty() {
                        return Err(syn::Error::new(
                            content.span(),
                            "specta: unsupported attribute syntax",
                        ));
                    }
                }

                let Some(id_key) = id_key else {
                    return Err(syn::Error::new(
                        key_span,
                        "specta: `identity` requires `key = \"...\"`",
                    ));
                };
                result.identity = Some(IdentityAttr {
                    key: id_key,
                    version,
                });
            } else if key == "inline" {
                result.inline = parse_bool_or_true_spanned(key_span, input)?;
            } else if key == "remote" {
                let (path, value_span) = parse_path(key_span, input)?;
                // The generated impl appends the derive input's own parameters, so a
                // path that already has arguments produced `Remote<T><T>`.
                if path
                    .segments
                    .iter()
                    .any(|segment| !matches!(segment.arguments, syn::PathArguments::None))
                {
                    return Err(syn::Error::new(
                        value_span,
                        "specta: `remote` must be a path without generic arguments; the derive input's parameters are applied automatically",
                    ));
                }
                result.remote = Some(path.to_token_stream());
            } else if key == "collect" {
                result.collect = Some(parse_bool_or_true_spanned(key_span, input)?);
            } else if key == "skip_attr" {
                let (name, _) = parse_string(key_span, input)?;
                result.skip_attrs.push(name);
            } else if key == "transparent" {
                specta_transparent = Some(parse_bool_or_true_spanned(key_span, input)?);
            } else if key == "bound" {
                let (bound_str, val_span) = parse_string(key_span, input)?;
                if bound_str.is_empty() {
                    // Empty string means explicitly no automatic bounds
                    result.bound = Some(Vec::new());
                } else {
                    // Parse where predicates from string
                    let where_clause_str = format!("where {bound_str}");
                    match syn::parse_str::<syn::WhereClause>(&where_clause_str) {
                        Ok(where_clause) => {
                            result.bound = Some(where_clause.predicates.into_iter().collect());
                        }
                        Err(e) => {
                            return Err(syn::Error::new(
                                val_span,
                                format!("Failed to parse bound attribute: {e}"),
                            ));
                        }
                    }
                }
            } else {
                return Err(unsupported_specta_attr(Scope::Container, key));
            }
            Ok(())
        })?;

        result.common = RustCAttr::from_syn_attrs(attrs, &result.skip_attrs)?;
        result.serde = serde::parse_container_attrs(attrs, &result.skip_attrs)?;

        // We generally want `#[serde(...)]` attributes to only be handled by the runtime but,
        // we make an exception for `#[serde(transparent)]`.
        result.transparent = match specta_transparent {
            Some(v) => v,
            None => result.serde.as_ref().is_some_and(|s| s.transparent),
        };

        Ok(result)
    }

    pub(crate) fn serde_transparent(&self) -> bool {
        self.serde.as_ref().is_some_and(|s| s.transparent)
    }
}
