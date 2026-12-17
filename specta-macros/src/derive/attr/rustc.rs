use std::borrow::Cow;

use proc_macro2::TokenStream;
use quote::quote;
use syn::{Expr, ExprLit, Lit, Meta, Result, spanned::Spanned};

use super::parse::{attr_ident, is_attr_skipped};

// Copy of `specta/src/datatype/named.rs`
#[derive(Clone)]
pub(crate) struct Deprecated {
    pub(crate) note: Option<Cow<'static, str>>,
    pub(crate) since: Option<Cow<'static, str>>,
}

impl Deprecated {
    pub const fn new() -> Self {
        Self {
            note: None,
            since: None,
        }
    }

    pub fn with_note(note: Cow<'static, str>) -> Self {
        Self {
            note: Some(note),
            since: None,
        }
    }

    pub fn with_since_note(since: Option<Cow<'static, str>>, note: Cow<'static, str>) -> Self {
        Self {
            note: Some(note),
            since,
        }
    }
}

#[derive(Default)]
pub(crate) struct RustCAttr {
    pub doc: String,
    pub deprecated: Option<Deprecated>,
}

impl RustCAttr {
    /// Reads `#[doc = "..."]` and `#[deprecated...]` directly from `syn::Attribute`s
    /// in a single pass, avoiding intermediate AST allocation or cloning.
    pub fn from_syn_attrs(attrs: &[syn::Attribute], skip_attrs: &[String]) -> Result<Self> {
        let mut doc = String::new();
        let mut deprecated = None;

        for attr in attrs {
            let ident = attr_ident(attr);
            if ident == "doc" {
                if !is_attr_skipped(attr, skip_attrs) {
                    append_doc_attr(&mut doc, attr);
                }
            } else if ident == "deprecated"
                && deprecated.is_none()
                && !is_attr_skipped(attr, skip_attrs)
            {
                deprecated = Some(parse_deprecated(attr)?);
            }
        }

        Ok(RustCAttr { doc, deprecated })
    }
}

pub(crate) fn append_doc_attr(doc: &mut String, attr: &syn::Attribute) {
    if let Meta::NameValue(nv) = &attr.meta
        && let Expr::Lit(ExprLit {
            lit: Lit::Str(s), ..
        }) = &nv.value
    {
        let line = s.value();
        if doc.is_empty() {
            *doc = line;
        } else {
            doc.push('\n');
            doc.push_str(&line);
        }
    }
}

pub(crate) fn parse_deprecated(attr: &syn::Attribute) -> Result<Deprecated> {
    match &attr.meta {
        Meta::Path(_) => Ok(Deprecated::new()),
        Meta::NameValue(nv) => match &nv.value {
            Expr::Lit(ExprLit {
                lit: Lit::Str(s), ..
            }) => Ok(Deprecated::with_note(s.value().into())),
            Expr::Lit(ExprLit { lit, .. }) => Err(syn::Error::new_spanned(lit, "expected string")),
            other => Err(syn::Error::new_spanned(other, "expected string")),
        },
        Meta::List(list) => {
            let mut since: Option<Cow<'static, str>> = None;
            let mut note: Option<Cow<'static, str>> = None;

            list.parse_nested_meta(|meta| {
                if meta.path.is_ident("since") {
                    if since.is_none() {
                        since = Some(Cow::Owned(parse_deprecated_str("since", &meta)?));
                    } else {
                        skip_meta_value(&meta)?;
                    }
                } else if meta.path.is_ident("note") {
                    if note.is_none() {
                        note = Some(Cow::Owned(parse_deprecated_str("note", &meta)?));
                    } else {
                        skip_meta_value(&meta)?;
                    }
                } else {
                    skip_meta_value(&meta)?;
                }
                Ok(())
            })?;

            Ok(Deprecated::with_since_note(since, note.unwrap_or_default()))
        }
    }
}

fn parse_deprecated_str(key: &str, meta: &syn::meta::ParseNestedMeta<'_>) -> Result<String> {
    if meta.input.peek(syn::Token![=]) {
        let value = meta.value()?;
        if value.peek(syn::LitStr) {
            return Ok(value.parse::<syn::LitStr>()?.value());
        }
        let span = value
            .parse::<Expr>()
            .map(|e| syn::spanned::Spanned::span(&e))
            .unwrap_or_else(|_| meta.path.span());
        return Err(syn::Error::new(
            span,
            format!("specta: deprecated `{key}` must be a string literal"),
        ));
    }

    Err(syn::Error::new(
        meta.path.span(),
        format!("specta: deprecated `{key}` must be a string literal"),
    ))
}

fn skip_meta_value(meta: &syn::meta::ParseNestedMeta<'_>) -> Result<()> {
    if meta.input.peek(syn::Token![=]) {
        let _ = meta.value()?.parse::<Expr>()?;
    } else if meta.input.peek(syn::token::Paren) {
        meta.parse_nested_meta(|nested| skip_meta_value(&nested))?;
    }
    Ok(())
}

/// Encodes `Option<&Deprecated>` as a `Copy` `Option<DepSpec>` literal:
/// `None` or `Some((Option<&'static str>, &'static str))`.
///
/// The generated code keeps this inside a `static` descriptor table so a
/// `definition` body does not build an owned `Option<Deprecated>` temporary
/// (and the drop flag, drop glue, and cleanup path that come with it) once
/// per monomorphisation.
pub(crate) fn deprecated_spec_tokens(deprecated: Option<&Deprecated>) -> TokenStream {
    let Some(Deprecated { note, since }) = deprecated else {
        return quote!(None);
    };
    let since = match since.as_deref() {
        Some(v) => quote!(Some(#v)),
        None => quote!(None),
    };
    let note = note.as_deref().unwrap_or("");
    quote!(Some((#since, #note)))
}

/// Encodes `Option<&Deprecated>` as an `#op::Dep(since, note)` bytecode op when present.
pub(crate) fn deprecated_op_tokens(
    op: &syn::Ident,
    deprecated: Option<&Deprecated>,
) -> Option<TokenStream> {
    let Deprecated { note, since } = deprecated?;
    let since = match since.as_deref() {
        Some(v) => quote!(Some(#v)),
        None => quote!(None),
    };
    let note = note.as_deref().unwrap_or("");
    Some(quote!(#op::Dep(#since, #note)))
}
