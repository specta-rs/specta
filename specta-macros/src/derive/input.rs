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
    Attribute, Data, DataEnum, DataStruct, DataUnion, DeriveInput, Field, Fields,
    FieldsNamed, FieldsUnnamed, Generics, Ident, Result, Token, Type, Variant, Visibility,
    WhereClause, braced, parenthesized,
    parse::{ParseStream, Parser, discouraged::Speculative as _},
    token,
};

pub(crate) fn parse(input: TokenStream) -> Result<DeriveInput> {
    if let Some(parsed) = fast::parse(&input) {
        return Ok(parsed);
    }
    parse_input.parse2(input)
}

/// A parser for the common shape of a derive input — a struct or enum
/// without generic parameters, whose attributes are `#[name]`,
/// `#[name(...)]` or `#[name = literal]` — that walks the token trees
/// directly instead of going through `syn`'s `ParseBuffer`.
///
/// `syn` first copies the whole input, every group included, into a
/// `TokenBuffer`, then peeks for each keyword by formatting an `Ident` into a
/// new `String`; inside a proc macro, which is built at opt-level 0, that was
/// most of the input parsing. This builds the same `syn` values (an
/// attribute's arguments are kept as their tokens, as `syn::MetaList` does)
/// and only descends into the groups it needs. Anything else (`None`) is left
/// to the full parser, which also reports every error.
mod fast {
    use proc_macro2::{Delimiter, Group, Spacing, TokenStream, TokenTree};
    use syn::{
        AttrStyle, Attribute, Data, DataEnum, DataStruct, DeriveInput, Expr, ExprLit, Field,
        Fields, FieldsNamed, FieldsUnnamed, Generics, Lit, MacroDelimiter, Meta,
        MetaList, MetaNameValue, Path, Token, Type, Variant, VisRestricted, Visibility,
        punctuated::Punctuated, token,
    };

    pub(super) fn parse(input: &TokenStream) -> Option<DeriveInput> {
        let trees: Vec<TokenTree> = input.clone().into_iter().collect();
        let mut rest = trees.as_slice();
        let attrs = attributes(&mut rest)?;
        let vis = visibility(&mut rest)?;
        let (keyword, ident) = match rest {
            [
                TokenTree::Ident(keyword),
                TokenTree::Ident(ident),
                tail @ ..,
            ] => {
                rest = tail;
                (keyword, ident.clone())
            }
            _ => return None,
        };
        // Comparing an `Ident` with a `str` formats it, so format it once.
        let data = match keyword.to_string().as_str() {
            "struct" => {
                let struct_token = Token![struct](keyword.span());
                let (fields, semi_token) = match rest {
                    [TokenTree::Group(group)] if group.delimiter() == Delimiter::Brace => {
                        (Fields::Named(fields_named(group)?), None)
                    }
                    [TokenTree::Group(group), TokenTree::Punct(semi)]
                        if group.delimiter() == Delimiter::Parenthesis && semi.as_char() == ';' =>
                    {
                        (
                            Fields::Unnamed(fields_unnamed(group)?),
                            Some(Token![;](semi.span())),
                        )
                    }
                    [TokenTree::Punct(semi)] if semi.as_char() == ';' => {
                        (Fields::Unit, Some(Token![;](semi.span())))
                    }
                    _ => return None,
                };
                Data::Struct(DataStruct {
                    struct_token,
                    fields,
                    semi_token,
                })
            }
            "enum" => {
                let [TokenTree::Group(group)] = rest else {
                    return None;
                };
                if group.delimiter() != Delimiter::Brace {
                    return None;
                }
                Data::Enum(DataEnum {
                    enum_token: Token![enum](keyword.span()),
                    brace_token: token::Brace(group.delim_span()),
                    variants: variants(group)?,
                })
            }
            _ => return None,
        };
        Some(DeriveInput {
            attrs,
            vis,
            ident,
            generics: Generics::default(),
            data,
        })
    }

    /// Outer attributes, as `syn` would parse them.
    fn attributes(rest: &mut &[TokenTree]) -> Option<Vec<Attribute>> {
        let mut attrs = Vec::new();
        while let [TokenTree::Punct(pound), TokenTree::Group(group), tail @ ..] = *rest {
            if pound.as_char() != '#' || group.delimiter() != Delimiter::Bracket {
                break;
            }
            attrs.push(Attribute {
                pound_token: Token![#](pound.span()),
                style: AttrStyle::Outer,
                bracket_token: token::Bracket(group.delim_span()),
                meta: meta(group)?,
            });
            *rest = tail;
        }
        Some(attrs)
    }

    fn meta(group: &Group) -> Option<Meta> {
        let trees: Vec<TokenTree> = group.stream().into_iter().collect();
        let (name, tail) = match trees.as_slice() {
            [TokenTree::Ident(name), tail @ ..] => (name, tail),
            _ => return None,
        };
        let path = Path::from(name.clone());
        match tail {
            [] => Some(Meta::Path(path)),
            [TokenTree::Group(args)] => Some(Meta::List(MetaList {
                path,
                delimiter: match args.delimiter() {
                    Delimiter::Parenthesis => {
                        MacroDelimiter::Paren(token::Paren(args.delim_span()))
                    }
                    Delimiter::Brace => MacroDelimiter::Brace(token::Brace(args.delim_span())),
                    Delimiter::Bracket => {
                        MacroDelimiter::Bracket(token::Bracket(args.delim_span()))
                    }
                    Delimiter::None => return None,
                },
                tokens: args.stream(),
            })),
            [TokenTree::Punct(eq), TokenTree::Literal(literal)] if eq.as_char() == '=' => {
                Some(Meta::NameValue(MetaNameValue {
                    path,
                    eq_token: Token![=](eq.span()),
                    value: Expr::Lit(ExprLit {
                        attrs: Vec::new(),
                        lit: Lit::new(literal.clone()),
                    }),
                }))
            }
            _ => None,
        }
    }

    /// `pub`, `pub(crate)`, `pub(self)`, `pub(super)` or nothing.
    fn visibility(rest: &mut &[TokenTree]) -> Option<Visibility> {
        let [TokenTree::Ident(keyword), tail @ ..] = *rest else {
            return Some(Visibility::Inherited);
        };
        if keyword != "pub" {
            return Some(Visibility::Inherited);
        }
        let pub_token = Token![pub](keyword.span());
        if let [TokenTree::Group(group), tail @ ..] = tail
            && group.delimiter() == Delimiter::Parenthesis
        {
            let trees: Vec<TokenTree> = group.stream().into_iter().collect();
            let [TokenTree::Ident(scope)] = trees.as_slice() else {
                return None;
            };
            if !matches!(scope.to_string().as_str(), "crate" | "self" | "super") {
                return None;
            }
            *rest = tail;
            return Some(Visibility::Restricted(VisRestricted {
                pub_token,
                paren_token: token::Paren(group.delim_span()),
                in_token: None,
                path: Box::new(Path::from(scope.clone())),
            }));
        }
        *rest = tail;
        Some(Visibility::Public(pub_token))
    }

    fn fields_named(group: &Group) -> Option<FieldsNamed> {
        let trees: Vec<TokenTree> = group.stream().into_iter().collect();
        let mut rest = trees.as_slice();
        let mut named = Punctuated::new();
        while !rest.is_empty() {
            let attrs = attributes(&mut rest)?;
            let vis = visibility(&mut rest)?;
            let [TokenTree::Ident(ident), TokenTree::Punct(colon), tail @ ..] = rest else {
                return None;
            };
            if colon.as_char() != ':' || colon.spacing() != Spacing::Alone {
                return None;
            }
            rest = tail;
            named.push_value(Field {
                attrs,
                vis,
                modifiers: Default::default(),
                ident: Some(ident.clone()),
                colon_token: Some(Token![:](colon.span())),
                ty: field_type(&mut rest)?,
                default: None,
            });
            comma(&mut rest, &mut named)?;
        }
        Some(FieldsNamed {
            brace_token: token::Brace(group.delim_span()),
            named,
        })
    }

    fn fields_unnamed(group: &Group) -> Option<FieldsUnnamed> {
        let trees: Vec<TokenTree> = group.stream().into_iter().collect();
        let mut rest = trees.as_slice();
        let mut unnamed = Punctuated::new();
        while !rest.is_empty() {
            let attrs = attributes(&mut rest)?;
            let vis = visibility(&mut rest)?;
            unnamed.push_value(Field {
                attrs,
                vis,
                modifiers: Default::default(),
                ident: None,
                colon_token: None,
                ty: field_type(&mut rest)?,
                default: None,
            });
            comma(&mut rest, &mut unnamed)?;
        }
        Some(FieldsUnnamed {
            paren_token: token::Paren(group.delim_span()),
            unnamed,
        })
    }

    fn variants(group: &Group) -> Option<Punctuated<Variant, Token![,]>> {
        let trees: Vec<TokenTree> = group.stream().into_iter().collect();
        let mut rest = trees.as_slice();
        let mut variants = Punctuated::new();
        while !rest.is_empty() {
            let attrs = attributes(&mut rest)?;
            let [TokenTree::Ident(ident), tail @ ..] = rest else {
                return None;
            };
            rest = tail;
            let fields = match rest {
                [TokenTree::Group(group), tail @ ..] if group.delimiter() == Delimiter::Brace => {
                    rest = tail;
                    Fields::Named(fields_named(group)?)
                }
                [TokenTree::Group(group), tail @ ..]
                    if group.delimiter() == Delimiter::Parenthesis =>
                {
                    rest = tail;
                    Fields::Unnamed(fields_unnamed(group)?)
                }
                _ => Fields::Unit,
            };
            let discriminant = match rest {
                [TokenTree::Punct(eq), tail @ ..] if eq.as_char() == '=' => {
                    rest = tail;
                    let value = super::split_discriminant(&mut rest)?;
                    if value.is_empty() {
                        return None;
                    }
                    Some((
                        Token![=](eq.span()),
                        Expr::Verbatim(value.iter().cloned().collect()),
                    ))
                }
                _ => None,
            };
            variants.push_value(Variant {
                attrs,
                ident: ident.clone(),
                fields,
                discriminant,
            });
            comma(&mut rest, &mut variants)?;
        }
        Some(variants)
    }

    /// A field type, as `verbatim_type` keeps it. A type starting with a group
    /// is parsed in full.
    fn field_type(rest: &mut &[TokenTree]) -> Option<Type> {
        let tokens = super::split_at_comma(rest);
        match tokens {
            [] => None,
            [TokenTree::Group(_), ..] => {
                syn::parse2(tokens.iter().cloned().collect::<TokenStream>()).ok()
            }
            _ => Some(
                super::option_path(tokens)
                    .unwrap_or_else(|| Type::Verbatim(tokens.iter().cloned().collect())),
            ),
        }
    }

    /// Consumes the `,` after an item, which only the last one may omit.
    fn comma<T>(rest: &mut &[TokenTree], list: &mut Punctuated<T, Token![,]>) -> Option<()> {
        match *rest {
            [] => Some(()),
            [TokenTree::Punct(comma), tail @ ..] if comma.as_char() == ',' => {
                list.push_punct(Token![,](comma.span()));
                *rest = tail;
                Some(())
            }
            _ => None,
        }
    }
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

/// `syn`'s `Variant` parser, keeping field types verbatim when the
/// container has no generic parameters.
fn parse_variant(input: ParseStream<'_>, verbatim: bool) -> Result<Variant> {
    if !verbatim {
        return input.parse();
    }

    let start = input.fork();
    let attrs = input.call(Attribute::parse_outer)?;
    let _visibility: Visibility = input.parse()?;
    let ident: Ident = input.parse()?;
    let fields = if input.peek(token::Brace) {
        Fields::Named(fields_named(input, true)?)
    } else if input.peek(token::Paren) {
        Fields::Unnamed(fields_unnamed(input, true)?)
    } else {
        Fields::Unit
    };
    if input.peek(Token![=]) {
        // Re-parse this variant with syn so its expression scanner handles the
        // discriminant (qualified paths, casts, generic arguments, ...).
        let variant: Variant = start.parse()?;
        input.advance_to(&start);
        return Ok(variant);
    }
    Ok(Variant {
        attrs,
        ident,
        fields,
        discriminant: None,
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
                    modifiers: Default::default(),
                    ident: Some(ident),
                    colon_token: Some(colon_token),
                    ty: verbatim_type(input)?,
                    default: None,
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
                    modifiers: Default::default(),
                    ident: None,
                    colon_token: None,
                    ty: verbatim_type(input)?,
                    default: None,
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
        attrs: Vec::new(),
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

/// Tracks generic-argument nesting while scanning for the next top-level comma.
struct CommaScanner {
    /// Generic-argument nesting depth (`<...>`).
    depth: usize,
    /// A `>` closes a `<` unless it is the second half of `->`.
    after_joint_minus: bool,
}

impl CommaScanner {
    fn new() -> Self {
        Self {
            depth: 0,
            after_joint_minus: false,
        }
    }

    /// Feeds one token to the scanner, returning whether it is the top-level
    /// comma that ends the type.
    fn is_end(&mut self, tree: &TokenTree) -> bool {
        if let TokenTree::Punct(punct) = tree {
            let mut end = false;
            match punct.as_char() {
                ',' if self.depth == 0 => end = true,
                '<' => self.depth += 1,
                '>' if self.depth > 0 && !self.after_joint_minus => {
                    self.depth -= 1;
                }
                _ => {}
            }
            self.after_joint_minus = punct.as_char() == '-' && punct.spacing() == Spacing::Joint;
            end
        } else {
            self.after_joint_minus = false;
            false
        }
    }
}

/// Splits off the tokens up to the next comma outside any `<...>`.
fn split_at_comma<'a>(rest: &mut &'a [TokenTree]) -> &'a [TokenTree] {
    let mut scanner = CommaScanner::new();
    let mut end = rest.len();
    for (index, tree) in rest.iter().enumerate() {
        if scanner.is_end(tree) {
            end = index;
            break;
        }
    }
    let (tokens, tail) = rest.split_at(end);
    *rest = tail;
    tokens
}

/// Splits an enum discriminant's tokens at the next top-level comma.
///
/// Returns `None` for an expression containing a `<` that is not a turbofish
/// generic argument list (comparisons, shifts, qualified paths, cast target
/// types). The full parser lets syn's expression scanner handle those.
fn split_discriminant<'a>(rest: &mut &'a [TokenTree]) -> Option<&'a [TokenTree]> {
    let mut scanner = DiscriminantScanner::new();
    let mut end = rest.len();
    for (index, tree) in rest.iter().enumerate() {
        match scanner.is_end(tree) {
            Some(true) => {
                end = index;
                break;
            }
            Some(false) => {}
            None => return None,
        }
    }
    let (tokens, tail) = rest.split_at(end);
    *rest = tail;
    Some(tokens)
}

/// Tracks nesting while scanning an expression's top-level comma.
struct DiscriminantScanner {
    depth: usize,
    after_joint_minus: bool,
    colons_before: u8,
    last_colon_joint: bool,
}

impl DiscriminantScanner {
    fn new() -> Self {
        Self {
            depth: 0,
            after_joint_minus: false,
            colons_before: 0,
            last_colon_joint: false,
        }
    }

    /// Feeds one token to the scanner. `Some(true)` means a top-level comma
    /// ends the discriminant, `Some(false)` continues, and `None` asks for
    /// the full parser.
    fn is_end(&mut self, tree: &TokenTree) -> Option<bool> {
        let mut is_colon = false;
        let mut colon_joint = false;
        let mut end = false;
        if let TokenTree::Punct(punct) = tree {
            match punct.as_char() {
                ',' if self.depth == 0 => end = true,
                '<' if self.depth > 0 || self.colons_before == 2 => self.depth += 1,
                '<' => return None,
                '>' if self.depth > 0 && !self.after_joint_minus => self.depth -= 1,
                ':' => {
                    is_colon = true;
                    colon_joint = punct.spacing() == Spacing::Joint;
                }
                _ => {}
            }
            self.after_joint_minus = punct.as_char() == '-' && punct.spacing() == Spacing::Joint;
        } else {
            self.after_joint_minus = false;
        }

        if is_colon {
            self.colons_before = if self.colons_before == 1 && self.last_colon_joint {
                2
            } else {
                1
            };
            self.last_colon_joint = colon_joint;
        } else {
            self.colons_before = 0;
            self.last_colon_joint = false;
        }
        Some(end)
    }
}

/// The tokens up to the next comma outside any `<...>`.
fn until_comma(input: ParseStream<'_>) -> Result<Vec<TokenTree>> {
    input.step(|cursor| {
        let mut scanner = CommaScanner::new();
        let mut tokens = Vec::new();
        let mut rest = *cursor;
        while let Some((tree, next)) = rest.token_tree() {
            if scanner.is_end(&tree) {
                break;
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

    /// The fast path builds the same input the full parser does, and leaves
    /// everything it does not handle (or that is an error) to it.
    #[test]
    fn fast_path_matches_the_full_parser() {
        use syn::parse::Parser;

        let inputs = [
            quote! {
                /// Docs.
                #[derive(Type)]
                #[serde(rename_all = "camelCase", tag = "t")]
                pub(crate) struct A {
                    #[serde(rename = "x")]
                    pub a: Option<Vec<u8>>,
                    pub(super) b: std::collections::HashMap<String, (u8, i8)>,
                    c: [u8; 4],
                    #[doc = "field"]
                    r#type: fn(u8) -> Option<u8>,
                }
            },
            quote! { pub struct B(pub u8, #[specta(type = String)] Option<u8>); },
            quote! { struct C; },
            quote! {
                #[deprecated]
                enum D {
                    #[serde(skip)]
                    A = 1,
                    B(u8, Option<u8>),
                    C { a: Vec<u8>, #[specta(optional)] b: Option<u8> },
                }
            },
        ];
        for input in inputs {
            let fast = super::fast::parse(&input).expect("fast path");
            let full = super::parse_input.parse2(input).expect("full parser");
            assert_eq!(
                fast.to_token_stream().to_string(),
                full.to_token_stream().to_string()
            );
            assert_eq!(fast.attrs.len(), full.attrs.len());
            for (fast, full) in fast.attrs.iter().zip(&full.attrs) {
                assert_eq!(
                    fast.meta.to_token_stream().to_string(),
                    full.meta.to_token_stream().to_string()
                );
                assert_eq!(
                    std::mem::discriminant(&fast.meta),
                    std::mem::discriminant(&full.meta)
                );
            }
        }

        for declined in [
            quote! { struct G<T> { a: T } },
            quote! { struct W where u8: Copy { a: u8 } },
            quote! { union U { a: u8 } },
            quote! { #[rustfmt::skip] struct P { a: u8 } },
            quote! { pub(in crate::a) struct V { a: u8 } },
            quote! { struct M { a: } },
        ] {
            assert!(super::fast::parse(&declined).is_none(), "{declined}");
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

    fn variant_names(input: proc_macro2::TokenStream) -> Vec<String> {
        match super::parse(input).map(|input| input.data) {
            Ok(syn::Data::Enum(data)) => data
                .variants
                .iter()
                .map(|variant| variant.ident.to_string())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Discriminants with shifts, comparisons, qualified paths or casts keep
    /// their following variants.
    #[test]
    fn enum_discriminants_do_not_swallow_following_variants() {
        assert_eq!(
            variant_names(quote! {
                enum Flags {
                    A = 1 << 0,
                    B = 1 << 1,
                    C = 3,
                }
            }),
            ["A", "B", "C"]
        );
        assert_eq!(
            variant_names(quote! {
                enum GenericFlags<T> {
                    A = 1 << 0,
                    B = 1 << 1,
                    C = if 1 < 2 { 1 } else { 2 },
                }
            }),
            ["A", "B", "C"]
        );
        // A turbofish's generic arguments are still skipped as a unit.
        assert_eq!(
            variant_names(quote! {
                enum Turbofish {
                    A = Foo::<1, 2>::VALUE,
                    B,
                }
            }),
            ["A", "B"]
        );
        // Commas inside a qualified path's generic arguments or a cast target
        // do not end the discriminant.
        assert_eq!(
            variant_names(quote! {
                enum Complex {
                    A = <HashMap<u8, u8> as Tr>::X,
                    B = 0 as Foo<u8, u16>,
                    C,
                }
            }),
            ["A", "B", "C"]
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
