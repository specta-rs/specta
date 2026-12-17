use proc_macro2::{Delimiter, Group, Span, TokenStream, TokenTree};
use syn::{
    Expr, Ident, Lit, Meta, Path, Result, Token, Type,
    ext::IdentExt,
    parse::{ParseStream, Parser},
    spanned::Spanned,
    token::Paren,
};

/// Wrap a fragment in an invisible group.
///
/// The tokens are unchanged — rustc's parser treats an invisible group as if it
/// were not there, so the expanded AST and its printed form are identical — but
/// the fragment becomes a single token tree.
///
/// Inside a proc macro, `proc_macro2` buffers the trees pushed onto a stream
/// and only hands them to the compiler when a stream is needed. Appending a
/// whole `TokenStream` (which is what `quote!` does to interpolate one) costs
/// three round trips through the proc-macro bridge: flush the destination,
/// flush the fragment, concatenate the two. A group costs one, when it is
/// built, and is then pushed like any other tree.
pub(crate) fn invisible(tokens: TokenStream) -> TokenTree {
    TokenTree::Group(Group::new(Delimiter::None, tokens))
}

/// Interpolates by writing straight into the stream `quote!` is building.
///
/// Use it instead of building a `TokenStream` for a fragment and interpolating
/// that (see [`invisible`]): the trees it writes are buffered with the rest.
pub(crate) struct Emit<F>(pub(crate) F);

impl<F: Fn(&mut TokenStream)> quote::ToTokens for Emit<F> {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        (self.0)(tokens)
    }
}

/// Returns the last segment's identifier of an attribute's path.
pub(crate) fn attr_ident(attr: &syn::Attribute) -> &Ident {
    &attr
        .path()
        .segments
        .last()
        .expect("Attribute path must have at least one segment")
        .ident
}

/// Whether `attr` is excluded by `#[specta(skip_attr = "...")]`.
///
/// This is useful for skipping attributes that accept non-standard shorthand
/// syntax (such as `#[tracing::instrument(fields(x = %x))]`) which should never
/// be interpreted as Specta or Serde metadata. The `Ident` is formatted once and
/// compared as a string (which spells raw identifiers the same way
/// `Ident::to_string` does): inside a proc macro every `Ident == str` formats
/// the ident again.
pub(crate) fn is_attr_skipped(attr: &syn::Attribute, skip_attrs: &[String]) -> bool {
    if skip_attrs.is_empty() {
        return false;
    }
    let name = attr_ident(attr).to_string();
    skip_attrs.contains(&name)
}

/// Parses one already-identified `#[specta(...)]` attribute, invoking `visit` for each item.
pub(crate) fn parse_specta_attr_list(
    attr: &syn::Attribute,
    ident: &Ident,
    mut visit: impl FnMut(&Ident, ParseStream<'_>) -> Result<()>,
) -> Result<()> {
    match &attr.meta {
        Meta::Path(_) | Meta::NameValue(_) => Err(syn::Error::new(
            ident.span(),
            "specta: invalid formatted attribute",
        )),
        Meta::List(list) => {
            if list.tokens.is_empty() {
                return Err(syn::Error::new(
                    ident.span(),
                    "specta: invalid formatted attribute",
                ));
            }

            (|input: ParseStream<'_>| {
                while !input.is_empty() {
                    if !input.peek(Ident::peek_any) {
                        return Err(syn::Error::new(
                            input.span(),
                            "specta: unsupported attribute syntax",
                        ));
                    }

                    let key = input.call(Ident::parse_any)?;
                    if input.peek(Token![::])
                        || !(input.is_empty()
                            || input.peek(Paren)
                            || input.peek(Token![=])
                            || input.peek(Token![,]))
                    {
                        return Err(syn::Error::new(
                            key.span(),
                            "specta: unsupported attribute syntax",
                        ));
                    }

                    visit(&key, input)?;

                    if input.peek(Token![,]) {
                        input.parse::<Token![,]>()?;
                    } else if !input.is_empty() {
                        return Err(syn::Error::new(
                            input.span(),
                            "specta: unsupported attribute syntax",
                        ));
                    }
                }
                Ok(())
            })
            .parse2(list.tokens.clone())
        }
    }
}

/// Visits every `key ...` item inside all `#[specta(...)]` attributes on `attrs`.
///
/// Unrelated attributes (`#[derive]`, `#[serde]`, `#[allow]`, `#[cfg]`, `#[error]`, ...)
/// are never touched or parsed here.
pub(crate) fn parse_specta_attrs(
    attrs: &[syn::Attribute],
    mut visit: impl FnMut(&Ident, ParseStream<'_>) -> Result<()>,
) -> Result<()> {
    for attr in attrs {
        let ident = attr_ident(attr);
        if ident == "specta" {
            parse_specta_attr_list(attr, ident, &mut visit)?;
        }
    }

    Ok(())
}

/// Consumes an invalid value after `=` (or a `(...)` group) solely to recover its span
/// for diagnostic parity with the previous AST-based attribute decoder.
fn consume_value_span(key_span: Span, input: ParseStream<'_>) -> Span {
    if input.peek(Token![=]) {
        let _ = input.parse::<Token![=]>();
        if input.peek(Lit) {
            if let Ok(lit) = input.parse::<Lit>() {
                return lit.span();
            }
        } else if let Ok(expr) = input.parse::<Expr>() {
            return expr.span();
        } else if let Ok(tt) = input.parse::<TokenTree>() {
            return tt.span();
        }
    } else if input.peek(Paren) {
        let _ = input.parse::<proc_macro2::Group>();
        return key_span;
    }
    key_span
}

pub(crate) fn parse_bool_or_true_spanned(key_span: Span, input: ParseStream<'_>) -> Result<bool> {
    if input.peek(Token![=]) {
        let eq = input.parse::<Token![=]>()?;
        if input.peek(syn::LitBool) {
            return Ok(input.parse::<syn::LitBool>()?.value());
        }
        let span = if input.peek(Lit) {
            input
                .parse::<Lit>()
                .map(|lit| lit.span())
                .unwrap_or_else(|_| eq.span())
        } else if let Ok(expr) = input.parse::<Expr>() {
            expr.span()
        } else {
            input.span()
        };
        return Err(syn::Error::new(
            span,
            "specta: expected boolean literal. Eg. `true` or `false`",
        ));
    }

    if input.peek(Paren) {
        let span = consume_value_span(key_span, input);
        return Err(syn::Error::new(
            span,
            "specta: expected boolean literal. Eg. `true` or `false`",
        ));
    }

    Ok(true)
}

pub(crate) fn parse_string(key_span: Span, input: ParseStream<'_>) -> Result<(String, Span)> {
    if input.peek(Token![=]) {
        input.parse::<Token![=]>()?;
        if input.peek(syn::LitStr) {
            let lit: syn::LitStr = input.parse()?;
            return Ok((lit.value(), lit.span()));
        }
        let span = if input.peek(Lit) {
            input
                .parse::<Lit>()
                .map(|lit| lit.span())
                .unwrap_or(key_span)
        } else if let Ok(expr) = input.parse::<Expr>() {
            expr.span()
        } else {
            input.span()
        };
        return Err(syn::Error::new(
            span,
            "specta: expected string literal. Eg. `\"somestring\"`",
        ));
    }

    let span = consume_value_span(key_span, input);
    Err(syn::Error::new(
        span,
        "specta: expected string literal. Eg. `\"somestring\"`",
    ))
}

pub(crate) fn parse_u32(key_span: Span, input: ParseStream<'_>) -> Result<u32> {
    if input.peek(Token![=]) {
        input.parse::<Token![=]>()?;
        if input.peek(syn::LitInt) {
            let lit: syn::LitInt = input.parse()?;
            return lit.base10_parse();
        }
        let span = if input.peek(Lit) {
            input
                .parse::<Lit>()
                .map(|lit| lit.span())
                .unwrap_or(key_span)
        } else if let Ok(expr) = input.parse::<Expr>() {
            expr.span()
        } else {
            input.span()
        };
        return Err(syn::Error::new(span, "specta: expected integer literal"));
    }

    let span = consume_value_span(key_span, input);
    Err(syn::Error::new(span, "specta: expected integer literal"))
}

pub(crate) fn parse_path(key_span: Span, input: ParseStream<'_>) -> Result<(Path, Span)> {
    if input.peek(Token![=]) {
        input.parse::<Token![=]>()?;
        if let Ok(path) = input.parse::<Path>() {
            let span = path.span();
            return Ok((path, span));
        }
        let span = if input.peek(Lit) {
            input
                .parse::<Lit>()
                .map(|lit| lit.span())
                .unwrap_or(key_span)
        } else {
            input.span()
        };
        return Err(syn::Error::new(
            span,
            "specta: expected path. Eg. `String` or `std::string::String`",
        ));
    }

    let span = consume_value_span(key_span, input);
    Err(syn::Error::new(
        span,
        "specta: expected path. Eg. `String` or `std::string::String`",
    ))
}

pub(crate) fn parse_type(key_span: Span, input: ParseStream<'_>) -> Result<Type> {
    if input.peek(Token![=]) {
        input.parse::<Token![=]>()?;
        let span = input.span();
        return input.parse::<Type>().map_err(|_| {
            syn::Error::new(
                span,
                "specta: expected type. Eg. `String`, `(String, i32)` or `Vec<T>`",
            )
        });
    }

    let span = consume_value_span(key_span, input);
    Err(syn::Error::new(
        span,
        "specta: expected type. Eg. `String`, `(String, i32)` or `Vec<T>`",
    ))
}

/// Checks whether a generic type parameter has `#[specta(skip_default_generic)]`.
pub(crate) fn parse_skip_default_generic(attrs: &[syn::Attribute]) -> Result<bool> {
    let mut skip = false;
    parse_specta_attrs(attrs, |key, input| {
        if key == "skip_default_generic" {
            skip = parse_bool_or_true_spanned(key.span(), input)?;
        } else if input.peek(Token![=]) || input.peek(Paren) {
            let _ = consume_value_span(key.span(), input);
        }
        Ok(())
    })?;
    Ok(skip)
}

/// The name an identifier is exported under: the identifier without its raw
/// prefix (`r#type` is exported as `type`).
///
/// This is an owned `String` because that is what the exported name becomes: a
/// string literal in the generated code. `proc_macro2` has no way to ask an
/// `Ident` whether it is raw without formatting it first, so the common case
/// cannot avoid the allocation — but the raw prefix is drained from the same
/// buffer instead of copying the remaining name into a second one.
pub(crate) fn unraw_raw_ident(ident: &Ident) -> String {
    let mut name = ident.to_string();
    if name.starts_with("r#") {
        name.drain(..2);
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_unrelated_attributes_with_arbitrary_syntax() {
        let input = syn::parse_str::<syn::DeriveInput>(
            r#"
                #[error("Circular dependency detected: {}", chain.join(" -> "))]
                #[tracing::instrument(fields(x = %x))]
                struct InheritanceError;
            "#,
        )
        .expect("test input should parse");

        parse_specta_attrs(&input.attrs, |_, _| Ok(()))
            .expect("unrelated attributes should be ignored");
    }

    #[test]
    fn rejects_unstructured_specta_arguments() {
        let input = syn::parse_str::<syn::DeriveInput>(
            r#"
                #[specta(collect = false, typo.missing)]
                struct Invalid;
            "#,
        )
        .expect("test input should parse");

        let res = parse_specta_attrs(&input.attrs, |key, input| {
            if key == "collect" {
                let _ = parse_bool_or_true_spanned(key.span(), input)?;
            }
            Ok(())
        });
        assert!(res.is_err());
    }
}
