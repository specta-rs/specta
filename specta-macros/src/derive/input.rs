//! Parses `#[derive(Type)]`'s input.
//!
//! This is `syn`'s `DeriveInput` parser, except that a container without
//! generic parameters keeps its field types as the tokens they were written
//! with (`Type::Verbatim`). Such a container only ever re-emits a field type,
//! and parsing it is most of what a derive costs: inside a proc macro every
//! keyword `syn` peeks for (`dyn`, `impl`, `fn`, ...) formats an `Ident` into a
//! new `String`, several times per path segment.

use proc_macro2::{Spacing, TokenStream, TokenTree};
use syn::{
    Attribute, Data, DataEnum, DataStruct, DataUnion, DeriveInput, Expr, Field, FieldMutability,
    Fields, FieldsNamed, FieldsUnnamed, Generics, Ident, Result, Token, Type, Variant, Visibility,
    WhereClause, braced, parenthesized,
    parse::{ParseStream, Parser},
    token,
};

pub(crate) fn parse(input: TokenStream) -> Result<DeriveInput> {
    parse_input.parse2(input)
}

fn parse_input(input: ParseStream<'_>) -> Result<DeriveInput> {
    let attrs = input.call(Attribute::parse_outer)?;
    let vis = input.parse::<Visibility>()?;

    let lookahead = input.lookahead1();
    if lookahead.peek(Token![struct]) {
        let struct_token = input.parse::<Token![struct]>()?;
        let ident = input.parse::<Ident>()?;
        let generics = input.parse::<Generics>()?;
        let verbatim = generics.params.is_empty();
        let (where_clause, fields, semi_token) = data_struct(input, verbatim)?;
        Ok(DeriveInput {
            attrs,
            vis,
            ident,
            generics: Generics {
                where_clause,
                ..generics
            },
            data: Data::Struct(DataStruct {
                struct_token,
                fields,
                semi_token,
            }),
        })
    } else if lookahead.peek(Token![enum]) {
        let enum_token = input.parse::<Token![enum]>()?;
        let ident = input.parse::<Ident>()?;
        let generics = input.parse::<Generics>()?;
        let verbatim = generics.params.is_empty();
        let where_clause = input.parse()?;
        let content;
        let brace_token = braced!(content in input);
        let variants = if verbatim {
            content.parse_terminated(|input| parse_variant(input, true), Token![,])?
        } else {
            content.parse_terminated(|input| parse_variant(input, false), Token![,])?
        };
        Ok(DeriveInput {
            attrs,
            vis,
            ident,
            generics: Generics {
                where_clause,
                ..generics
            },
            data: Data::Enum(DataEnum {
                enum_token,
                brace_token,
                variants,
            }),
        })
    } else if lookahead.peek(Token![union]) {
        let union_token = input.parse::<Token![union]>()?;
        let ident = input.parse::<Ident>()?;
        let generics = input.parse::<Generics>()?;
        let where_clause = input.parse()?;
        let fields = input.parse()?;
        Ok(DeriveInput {
            attrs,
            vis,
            ident,
            generics: Generics {
                where_clause,
                ..generics
            },
            data: Data::Union(DataUnion {
                union_token,
                fields,
            }),
        })
    } else {
        Err(lookahead.error())
    }
}

/// `syn`'s `data_struct`.
fn data_struct(
    input: ParseStream<'_>,
    verbatim: bool,
) -> Result<(Option<WhereClause>, Fields, Option<Token![;]>)> {
    let mut lookahead = input.lookahead1();
    let mut where_clause = None;
    if lookahead.peek(Token![where]) {
        where_clause = Some(input.parse()?);
        lookahead = input.lookahead1();
    }

    if where_clause.is_none() && lookahead.peek(token::Paren) {
        let fields = fields_unnamed(input, verbatim)?;

        lookahead = input.lookahead1();
        if lookahead.peek(Token![where]) {
            where_clause = Some(input.parse()?);
            lookahead = input.lookahead1();
        }

        if lookahead.peek(Token![;]) {
            let semi = input.parse()?;
            Ok((where_clause, Fields::Unnamed(fields), Some(semi)))
        } else {
            Err(lookahead.error())
        }
    } else if lookahead.peek(token::Brace) {
        Ok((
            where_clause,
            Fields::Named(fields_named(input, verbatim)?),
            None,
        ))
    } else if lookahead.peek(Token![;]) {
        let semi = input.parse()?;
        Ok((where_clause, Fields::Unit, Some(semi)))
    } else {
        Err(lookahead.error())
    }
}

/// `syn`'s `Variant` parser.
fn parse_variant(input: ParseStream<'_>, verbatim: bool) -> Result<Variant> {
    let attrs = input.call(Attribute::parse_outer)?;
    let _visibility: Visibility = input.parse()?;
    let ident: Ident = input.parse()?;
    let fields = if input.peek(token::Brace) {
        Fields::Named(fields_named(input, verbatim)?)
    } else if input.peek(token::Paren) {
        Fields::Unnamed(fields_unnamed(input, verbatim)?)
    } else {
        Fields::Unit
    };
    let discriminant = if input.peek(Token![=]) {
        let eq_token: Token![=] = input.parse()?;
        // Only the tokens are needed, and `syn` without its `full` feature
        // cannot parse every expression anyway.
        Some((eq_token, Expr::Verbatim(until_comma(input)?)))
    } else {
        None
    };
    Ok(Variant {
        attrs,
        ident,
        fields,
        discriminant,
    })
}

fn fields_named(input: ParseStream<'_>, verbatim: bool) -> Result<FieldsNamed> {
    if !verbatim {
        return input.parse();
    }
    let content;
    Ok(FieldsNamed {
        brace_token: braced!(content in input),
        named: content.parse_terminated(
            |input| {
                let attrs = input.call(Attribute::parse_outer)?;
                let vis = input.parse()?;
                let ident = input.parse()?;
                let colon_token = input.parse()?;
                Ok(Field {
                    attrs,
                    vis,
                    mutability: FieldMutability::None,
                    ident: Some(ident),
                    colon_token: Some(colon_token),
                    ty: verbatim_type(input)?,
                })
            },
            Token![,],
        )?,
    })
}

fn fields_unnamed(input: ParseStream<'_>, verbatim: bool) -> Result<FieldsUnnamed> {
    if !verbatim {
        return input.parse();
    }
    let content;
    Ok(FieldsUnnamed {
        paren_token: parenthesized!(content in input),
        unnamed: content.parse_terminated(
            |input| {
                Ok(Field {
                    attrs: input.call(Attribute::parse_outer)?,
                    vis: input.parse()?,
                    mutability: FieldMutability::None,
                    ident: None,
                    colon_token: None,
                    ty: verbatim_type(input)?,
                })
            },
            Token![,],
        )?,
    })
}

/// A field type, kept as its tokens.
///
/// A type that may be `Option<T>` (which the derive records on the field), or
/// that starts with a group, is parsed: the derive inspects those syntactically.
fn verbatim_type(input: ParseStream<'_>) -> Result<Type> {
    let inspected = match input.cursor().token_tree() {
        Some((TokenTree::Ident(ident), _)) => {
            matches!(ident.to_string().as_str(), "Option" | "std" | "core")
        }
        Some((TokenTree::Punct(punct), _)) => punct.as_char() == ':',
        Some((TokenTree::Group(_), _)) => true,
        _ => false,
    };
    if inspected {
        return input.parse();
    }
    let tokens = until_comma(input)?;
    if tokens.is_empty() {
        // Let `syn` report the missing type.
        return input.parse();
    }
    Ok(Type::Verbatim(tokens))
}

/// The tokens up to the next comma outside any `<...>`, which a type's
/// generic arguments are not grouped by.
fn until_comma(input: ParseStream<'_>) -> Result<TokenStream> {
    input.step(|cursor| {
        let mut tokens = TokenStream::new();
        let mut rest = *cursor;
        let mut depth = 0usize;
        // A `>` closes a `<` unless it is the second half of `->`.
        let mut after_joint_minus = false;
        while let Some((tree, next)) = rest.token_tree() {
            if let TokenTree::Punct(punct) = &tree {
                match punct.as_char() {
                    ',' if depth == 0 => break,
                    '<' => depth += 1,
                    '>' if !after_joint_minus => depth = depth.saturating_sub(1),
                    _ => {}
                }
                after_joint_minus = punct.as_char() == '-' && punct.spacing() == Spacing::Joint;
            } else {
                after_joint_minus = false;
            }
            tokens.extend([tree]);
            rest = next;
        }
        Ok((tokens, rest))
    })
}

#[cfg(test)]
mod tests {
    use quote::{ToTokens, quote};

    fn field_types(input: proc_macro2::TokenStream) -> Vec<String> {
        match super::parse(input).map(|input| input.data) {
            Ok(syn::Data::Struct(data)) => data
                .fields
                .iter()
                .map(|field| field.ty.to_token_stream().to_string())
                .collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn verbatim_types_end_at_top_level_commas() {
        assert_eq!(
            field_types(quote! {
                struct A {
                    a: std::collections::HashMap<String, Vec<(u8, i8)>>,
                    b: fn(u8, u16) -> Option<u32>,
                    c: [u8; 4],
                    d: Box<dyn Fn(u8) -> u8>,
                    e: <T as Trait>::Assoc,
                }
            }),
            [
                "std :: collections :: HashMap < String , Vec < (u8 , i8) > >",
                "fn (u8 , u16) -> Option < u32 >",
                "[u8 ; 4]",
                "Box < dyn Fn (u8) -> u8 >",
                "< T as Trait > :: Assoc",
            ]
        );
    }
}
