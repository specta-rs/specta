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
        Some((
            eq_token,
            Expr::Verbatim(until_comma(input)?.into_iter().collect()),
        ))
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
/// The derive inspects a field type for one thing: whether it is `Option<T>`
/// (see `is_option_type`), which only depends on its path. Such a type is
/// returned as a path whose generic arguments are kept as their tokens. A
/// type that starts with a group (a tuple, array or a macro's `$ty`) is
/// parsed in full, so a parenthesized or grouped `Option` is still seen.
fn verbatim_type(input: ParseStream<'_>) -> Result<Type> {
    if let Some((TokenTree::Group(_), _)) = input.cursor().token_tree() {
        return input.parse();
    }
    let tokens = until_comma(input)?;
    if tokens.is_empty() {
        // Let `syn` report the missing type.
        return input.parse();
    }
    Ok(option_path(&tokens).unwrap_or_else(|| Type::Verbatim(tokens.into_iter().collect())))
}

/// `Option<...>`, `std::option::Option<...>` or `core::option::Option<...>`
/// (optionally with a leading `::` or a turbofish) as a path, with the
/// generic arguments kept as their tokens. `None` for any other type.
///
/// The tokens are re-emitted exactly as written: every punctuation keeps its
/// span, and the arguments' own tokens are untouched.
fn option_path(tokens: &[TokenTree]) -> Option<Type> {
    let mut rest = tokens;
    let take_sep = |rest: &mut &[TokenTree]| match rest {
        [TokenTree::Punct(a), TokenTree::Punct(b), tail @ ..]
            if a.as_char() == ':' && a.spacing() == Spacing::Joint && b.as_char() == ':' =>
        {
            let sep = Token![::]([a.span(), b.span()]);
            *rest = tail;
            Some(sep)
        }
        _ => None,
    };
    let leading_colon = take_sep(&mut rest);

    let mut segments = syn::punctuated::Punctuated::<syn::PathSegment, Token![::]>::new();
    let ident = |tree: Option<&TokenTree>, name: &str| match tree {
        Some(TokenTree::Ident(ident)) if ident == name => Some(ident.clone()),
        _ => None,
    };
    let Some(TokenTree::Ident(first)) = rest.first() else {
        return None;
    };
    // Comparing an `Ident` with a `str` formats it, so format it once.
    match first.to_string().as_str() {
        "Option" => {
            segments.push_value(first.clone().into());
            rest = &rest[1..];
        }
        "std" | "core" => {
            segments.push_value(first.clone().into());
            rest = &rest[1..];
            for name in ["option", "Option"] {
                let sep = take_sep(&mut rest)?;
                segments.push_punct(sep);
                segments.push_value(ident(rest.first(), name)?.into());
                rest = &rest[1..];
            }
        }
        _ => return None,
    }

    if !rest.is_empty() {
        let colon2_token = take_sep(&mut rest);
        let (TokenTree::Punct(lt), [args @ .., TokenTree::Punct(gt)]) = (rest.first()?, &rest[1..])
        else {
            return None;
        };
        if lt.as_char() != '<' || gt.as_char() != '>' || !closes_at_end(args) {
            return None;
        }
        let mut arguments = syn::punctuated::Punctuated::new();
        arguments.push_value(syn::GenericArgument::Type(Type::Verbatim(
            args.iter().cloned().collect(),
        )));
        segments.last_mut()?.arguments =
            syn::PathArguments::AngleBracketed(syn::AngleBracketedGenericArguments {
                colon2_token,
                lt_token: Token![<](lt.span()),
                args: arguments,
                gt_token: Token![>](gt.span()),
            });
    }

    Some(Type::Path(syn::TypePath {
        qself: None,
        path: syn::Path {
            leading_colon,
            segments,
        },
    }))
}

/// Whether `args` (the tokens between an opening `<` and a final `>`) leave
/// that final `>` closing the opening `<`, i.e. it is not followed by more
/// path segments such as `Option<T>::Assoc` would be.
fn closes_at_end(args: &[TokenTree]) -> bool {
    let mut depth = 0usize;
    let mut after_joint_minus = false;
    for tree in args {
        if let TokenTree::Punct(punct) = tree {
            match punct.as_char() {
                '<' => depth += 1,
                '>' if !after_joint_minus => match depth.checked_sub(1) {
                    Some(d) => depth = d,
                    None => return false,
                },
                _ => {}
            }
            after_joint_minus = punct.as_char() == '-' && punct.spacing() == Spacing::Joint;
        } else {
            after_joint_minus = false;
        }
    }
    depth == 0 && !args.is_empty()
}

/// The tokens up to the next comma outside any `<...>`, which a type's
/// generic arguments are not grouped by.
fn until_comma(input: ParseStream<'_>) -> Result<Vec<TokenTree>> {
    input.step(|cursor| {
        let mut tokens = Vec::new();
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
            tokens.push(tree);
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

    /// `Option` is the one thing the derive inspects on a field type, so its
    /// spellings are kept as a path (with verbatim arguments); every other
    /// type, including paths that merely end in `Option`, stays verbatim.
    #[test]
    fn option_paths_are_recognised_without_parsing_the_type() {
        let input = quote! {
            struct A {
                a: Option<u32>,
                b: std::option::Option<Vec<u8>>,
                c: ::core::option::Option<(u8, i8)>,
                d: Option::<u8>,
                e: Option,
                f: Option<T>::Assoc,
                g: wire::Option<u8>,
                h: std::option::Some<u8>,
                i: std::collections::HashMap<String, Option<u8>>,
                j: Optional<u8>,
            }
        };
        let Ok(syn::Data::Struct(data)) = super::parse(input).map(|input| input.data) else {
            panic!("struct");
        };
        let kinds = data
            .fields
            .iter()
            .map(|field| match &field.ty {
                syn::Type::Path(_) => "path",
                syn::Type::Verbatim(_) => "verbatim",
                _ => "parsed",
            })
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                "path", "path", "path", "path", "path", "verbatim", "verbatim", "verbatim",
                "verbatim", "verbatim"
            ]
        );
        let printed = data
            .fields
            .iter()
            .take(4)
            .map(|field| field.ty.to_token_stream().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            printed,
            [
                "Option < u32 >",
                "std :: option :: Option < Vec < u8 >>",
                ":: core :: option :: Option < (u8 , i8) >",
                "Option :: < u8 >",
            ]
        );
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
                "std :: collections :: HashMap < String , Vec < (u8 , i8) >>",
                "fn (u8 , u16) -> Option < u32 >",
                "[u8 ; 4]",
                "Box < dyn Fn (u8) -> u8 >",
                "< T as Trait > :: Assoc",
            ]
        );
    }
}
