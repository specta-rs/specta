use proc_macro2::TokenStream;
use quote::quote;
use syn::{Attribute, LitStr, Meta, Result, Type, meta::ParseNestedMeta};

use super::Scope;
use crate::derive::attr::parse::invisible;

#[derive(Clone)]
struct ConversionType {
    type_src: String,
    ty: Type,
}

#[derive(Copy, Clone)]
enum RenameRule {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

impl RenameRule {
    fn parse(lit: &LitStr) -> Result<Self> {
        Ok(match lit.value().as_str() {
            "lowercase" => Self::Lower,
            "UPPERCASE" => Self::Upper,
            "PascalCase" => Self::Pascal,
            "camelCase" => Self::Camel,
            "snake_case" => Self::Snake,
            "SCREAMING_SNAKE_CASE" => Self::ScreamingSnake,
            "kebab-case" => Self::Kebab,
            "SCREAMING-KEBAB-CASE" => Self::ScreamingKebab,
            _ => {
                return Err(syn::Error::new(
                    lit.span(),
                    format!("unsupported serde casing: `{}`", lit.value()),
                ));
            }
        })
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Lower => "lowercase",
            Self::Upper => "UPPERCASE",
            Self::Pascal => "PascalCase",
            Self::Camel => "camelCase",
            Self::Snake => "snake_case",
            Self::ScreamingSnake => "SCREAMING_SNAKE_CASE",
            Self::Kebab => "kebab-case",
            Self::ScreamingKebab => "SCREAMING-KEBAB-CASE",
        }
    }
}

#[derive(Default)]
struct ContainerAttrs {
    rename_serialize: Option<String>,
    rename_deserialize: Option<String>,
    rename_all_serialize: Option<RenameRule>,
    rename_all_deserialize: Option<RenameRule>,
    rename_all_fields_serialize: Option<RenameRule>,
    rename_all_fields_deserialize: Option<RenameRule>,
    tag: Option<String>,
    content: Option<String>,
    untagged: bool,
    default: bool,
    transparent: bool,
    deny_unknown_fields: bool,
    from: Option<ConversionType>,
    try_from: Option<ConversionType>,
    into: Option<ConversionType>,
    variant_identifier: bool,
    field_identifier: bool,
}

#[derive(Default)]
struct VariantAttrs {
    rename_serialize: Option<String>,
    rename_deserialize: Option<String>,
    aliases: Vec<String>,
    rename_all_serialize: Option<RenameRule>,
    rename_all_deserialize: Option<RenameRule>,
    skip_serializing: bool,
    skip_deserializing: bool,
    has_serialize_with: bool,
    has_deserialize_with: bool,
    has_with: bool,
    other: bool,
    untagged: bool,
}

#[derive(Default)]
struct FieldAttrs {
    rename_serialize: Option<String>,
    rename_deserialize: Option<String>,
    aliases: Vec<String>,
    default: bool,
    flatten: bool,
    skip_serializing: bool,
    skip_deserializing: bool,
    skip_serializing_if: Option<String>,
    has_serialize_with: bool,
    has_deserialize_with: bool,
    has_with: bool,
}

/// Where lowered attributes are written.
pub(crate) enum AttributeTarget {
    /// Append `#target.insert(key, value);` statements to the block being built.
    ///
    /// Used for containers and variants, whose attributes are written through a
    /// place expression (`e.attributes`) on a value that is mutated in place.
    Statements(TokenStream),
    /// Append `.attribute(key, value)` calls to the expression being built.
    ///
    /// A field's whole value is one expression, so its metadata is chained onto
    /// it instead of being bound to a `let mut` and mutated statement by
    /// statement.
    Chain,
}

/// One lowered runtime attribute: its key and the expression producing its value.
type AttributeEntry = (&'static str, TokenStream);

pub(crate) fn lower_runtime_attributes<'a>(
    type_trait: &syn::Ident,
    scope: Scope,
    target: AttributeTarget,
    raw_attrs: impl Iterator<Item = &'a Attribute>,
    generics: Option<crate::derive::GenericsContext<'_>>,
) -> Result<Option<TokenStream>> {
    Ok(match scope {
        Scope::Container => parse_container_attrs(raw_attrs)?.and_then(|attrs| {
            write(
                &target,
                container_entries(type_trait, attrs, Conversions::Resolve(generics)),
            )
        }),
        Scope::Variant => {
            parse_variant_attrs(raw_attrs)?.and_then(|attrs| write(&target, variant_entries(attrs)))
        }
        Scope::Field => {
            parse_field_attrs(raw_attrs)?.and_then(|attrs| write(&target, field_entries(attrs)))
        }
    })
}

/// Lowers the container attributes of a type whose shape `#[specta(type = ..)]`
/// replaced, for recording on its declaration.
///
/// They are the same entries as for the struct/enum node, except that a
/// conversion type is recorded only as written. The override fixes the wire
/// shape, so a conversion cannot change it, and resolving the type would
/// register it and export a declaration nothing references.
pub(crate) fn lower_declaration_attributes<'a>(
    type_trait: &syn::Ident,
    target: AttributeTarget,
    raw_attrs: impl Iterator<Item = &'a Attribute>,
) -> Result<Option<TokenStream>> {
    Ok(parse_container_attrs(raw_attrs)?.and_then(|attrs| {
        write(
            &target,
            container_entries(type_trait, attrs, Conversions::SourceOnly),
        )
    }))
}

/// Whether the container is `#[serde(transparent)]`.
pub(crate) fn is_transparent<'a>(raw_attrs: impl Iterator<Item = &'a Attribute>) -> Result<bool> {
    Ok(parse_container_attrs(raw_attrs)?.is_some_and(|attrs| attrs.transparent))
}

/// The `Type`s named by a container's serde `from`/`try_from`/`into` attributes.
///
/// The derive scans them exactly like a field type, because a conversion can name
/// a type parameter that no exported field mentions — `#[serde(into = "Vec<T>")]`
/// on a container whose only field holding `T` is skipped. That parameter still
/// needs a `Type` bound and an entry in the declaration's generic list.
pub(crate) fn conversion_types<'a>(
    attrs: impl Iterator<Item = &'a Attribute>,
) -> Result<Vec<Type>> {
    Ok(parse_container_attrs(attrs)?
        .map(|attrs| {
            [attrs.from, attrs.try_from, attrs.into]
                .into_iter()
                .flatten()
                .map(|conversion| conversion.ty)
                .collect()
        })
        .unwrap_or_default())
}

/// How a container's serde `from`/`try_from`/`into` types are recorded.
#[derive(Copy, Clone)]
enum Conversions<'a> {
    /// Record the type as written and its resolved `DataType`.
    Resolve(Option<crate::derive::GenericsContext<'a>>),
    /// Record only the type as written.
    SourceOnly,
}

/// Writes `entries` to `target`, as statements or as chained calls.
///
/// Returns `None` when there is nothing to write. An attribute list that only
/// carries keys Specta does not lower — `#[serde(bound = "..")]`,
/// `#[serde(crate = "..")]` or an unknown one — would otherwise still produce an
/// empty `Some`, which makes callers emit an empty block and take the slow path
/// around `Field`.
fn write(target: &AttributeTarget, entries: Vec<AttributeEntry>) -> Option<TokenStream> {
    if entries.is_empty() {
        return None;
    }

    let keys = entries.iter().map(|(key, _)| key);
    let values = entries.iter().map(|(_, value)| value);

    // Each entry is one token template rather than a `quote!` of its own that is
    // then copied into this one: the values carry a string literal and a method
    // call each, so the second pass doubled the cost of the common case.
    Some(match target {
        AttributeTarget::Statements(target) => {
            // A place expression like `e.attributes`, already a group so that
            // interpolating it once per entry does not copy its tokens each time.
            let target = invisible(target.clone());
            quote!(#( #target.insert(#keys, #values); )*)
        }
        AttributeTarget::Chain => quote!(#( .attribute(#keys, #values) )*),
    })
}

fn parse_container_attrs<'a>(
    attrs: impl Iterator<Item = &'a Attribute>,
) -> Result<Option<ContainerAttrs>> {
    let mut parsed = ContainerAttrs::default();
    let mut found = false;

    for attr in attrs.filter(|attr| attr.path().is_ident("serde")) {
        let Meta::List(list) = &attr.meta else {
            continue;
        };

        found = true;
        list.parse_nested_meta(|meta| parse_container_meta(&mut parsed, meta))?;
    }

    Ok(found.then_some(parsed))
}

fn parse_variant_attrs<'a>(
    attrs: impl Iterator<Item = &'a Attribute>,
) -> Result<Option<VariantAttrs>> {
    let mut parsed = VariantAttrs::default();
    let mut found = false;

    for attr in attrs.filter(|attr| attr.path().is_ident("serde")) {
        let Meta::List(list) = &attr.meta else {
            continue;
        };

        found = true;
        list.parse_nested_meta(|meta| parse_variant_meta(&mut parsed, meta))?;
    }

    Ok(found.then_some(parsed))
}

fn parse_field_attrs<'a>(attrs: impl Iterator<Item = &'a Attribute>) -> Result<Option<FieldAttrs>> {
    let mut parsed = FieldAttrs::default();
    let mut found = false;

    for attr in attrs.filter(|attr| attr.path().is_ident("serde")) {
        let Meta::List(list) = &attr.meta else {
            continue;
        };

        found = true;
        list.parse_nested_meta(|meta| parse_field_meta(&mut parsed, meta))?;
    }

    Ok(found.then_some(parsed))
}

fn parse_container_meta(target: &mut ContainerAttrs, meta: ParseNestedMeta<'_>) -> Result<()> {
    if meta.path.is_ident("rename") {
        parse_rename(
            &meta,
            &mut target.rename_serialize,
            &mut target.rename_deserialize,
        )?;
    } else if meta.path.is_ident("rename_all") {
        parse_rename_all(
            &meta,
            &mut target.rename_all_serialize,
            &mut target.rename_all_deserialize,
        )?;
    } else if meta.path.is_ident("rename_all_fields") {
        parse_rename_all(
            &meta,
            &mut target.rename_all_fields_serialize,
            &mut target.rename_all_fields_deserialize,
        )?;
    } else if meta.path.is_ident("tag") {
        target.tag = Some(parse_string_assignment(&meta)?);
    } else if meta.path.is_ident("content") {
        target.content = Some(parse_string_assignment(&meta)?);
    } else if meta.path.is_ident("untagged") {
        target.untagged = true;
    } else if meta.path.is_ident("default") {
        parse_default_assignment(&meta)?;
        target.default = true;
    } else if meta.path.is_ident("transparent") {
        target.transparent = true;
    } else if meta.path.is_ident("deny_unknown_fields") {
        target.deny_unknown_fields = true;
    } else if meta.path.is_ident("from") {
        target.from = Some(parse_conversion_assignment(&meta)?);
    } else if meta.path.is_ident("try_from") {
        target.try_from = Some(parse_conversion_assignment(&meta)?);
    } else if meta.path.is_ident("into") {
        target.into = Some(parse_conversion_assignment(&meta)?);
    } else if meta.path.is_ident("variant_identifier") {
        target.variant_identifier = true;
    } else if meta.path.is_ident("field_identifier") {
        target.field_identifier = true;
    } else {
        skip_unknown_meta(&meta)?;
    }

    Ok(())
}

fn parse_variant_meta(target: &mut VariantAttrs, meta: ParseNestedMeta<'_>) -> Result<()> {
    if meta.path.is_ident("rename") {
        parse_rename(
            &meta,
            &mut target.rename_serialize,
            &mut target.rename_deserialize,
        )?;
    } else if meta.path.is_ident("alias") {
        target.aliases.push(parse_string_assignment(&meta)?);
    } else if meta.path.is_ident("rename_all") {
        parse_rename_all(
            &meta,
            &mut target.rename_all_serialize,
            &mut target.rename_all_deserialize,
        )?;
    } else if meta.path.is_ident("skip") {
        target.skip_serializing = true;
        target.skip_deserializing = true;
    } else if meta.path.is_ident("skip_serializing") {
        target.skip_serializing = true;
    } else if meta.path.is_ident("skip_deserializing") {
        target.skip_deserializing = true;
    } else if meta.path.is_ident("serialize_with") {
        target.has_serialize_with = true;
        parse_string_assignment(&meta)?;
    } else if meta.path.is_ident("deserialize_with") {
        target.has_deserialize_with = true;
        parse_string_assignment(&meta)?;
    } else if meta.path.is_ident("with") {
        target.has_with = true;
        parse_string_assignment(&meta)?;
    } else if meta.path.is_ident("other") {
        target.other = true;
    } else if meta.path.is_ident("untagged") {
        target.untagged = true;
    } else {
        skip_unknown_meta(&meta)?;
    }

    Ok(())
}

fn parse_field_meta(target: &mut FieldAttrs, meta: ParseNestedMeta<'_>) -> Result<()> {
    if meta.path.is_ident("rename") {
        parse_rename(
            &meta,
            &mut target.rename_serialize,
            &mut target.rename_deserialize,
        )?;
    } else if meta.path.is_ident("alias") {
        target.aliases.push(parse_string_assignment(&meta)?);
    } else if meta.path.is_ident("default") {
        parse_default_assignment(&meta)?;
        target.default = true;
    } else if meta.path.is_ident("flatten") {
        target.flatten = true;
    } else if meta.path.is_ident("skip") {
        target.skip_serializing = true;
        target.skip_deserializing = true;
    } else if meta.path.is_ident("skip_serializing") {
        target.skip_serializing = true;
    } else if meta.path.is_ident("skip_deserializing") {
        target.skip_deserializing = true;
    } else if meta.path.is_ident("skip_serializing_if") {
        target.skip_serializing_if = Some(parse_string_assignment(&meta)?);
    } else if meta.path.is_ident("serialize_with") {
        target.has_serialize_with = true;
        parse_string_assignment(&meta)?;
    } else if meta.path.is_ident("deserialize_with") {
        target.has_deserialize_with = true;
        parse_string_assignment(&meta)?;
    } else if meta.path.is_ident("with") {
        target.has_with = true;
        parse_string_assignment(&meta)?;
    } else {
        skip_unknown_meta(&meta)?;
    }

    Ok(())
}

/// Consume the value attached to an unrecognized serde attribute so parsing of the surrounding
/// attribute list can continue (e.g. `#[serde(expecting = "...", rename_all = "camelCase")]`).
///
/// These attributes don't affect the exported type's wire shape, so specta intentionally ignores
/// them — just like it already does for unrecognized path-only attributes (e.g. `field_identifier`
/// on a struct). Without this, `syn`'s `parse_nested_meta` would error with `expected `,`` on the
/// leftover `= value` or `(...)` tokens.
fn skip_unknown_meta(meta: &ParseNestedMeta<'_>) -> Result<()> {
    if meta.input.peek(syn::Token![=]) {
        meta.value()?.parse::<syn::Expr>()?;
    } else if meta.input.peek(syn::token::Paren) {
        meta.parse_nested_meta(|meta| skip_unknown_meta(&meta))?;
    }

    Ok(())
}

fn parse_rename(
    meta: &ParseNestedMeta<'_>,
    rename_serialize: &mut Option<String>,
    rename_deserialize: &mut Option<String>,
) -> Result<()> {
    if meta.input.peek(syn::Token![=]) {
        let value = parse_string_assignment(meta)?;
        *rename_serialize = Some(value.clone());
        *rename_deserialize = Some(value);
        return Ok(());
    }

    meta.parse_nested_meta(|meta| {
        if meta.path.is_ident("serialize") {
            *rename_serialize = Some(parse_string_assignment(&meta)?);
        } else if meta.path.is_ident("deserialize") {
            *rename_deserialize = Some(parse_string_assignment(&meta)?);
        }

        Ok(())
    })
}

fn parse_rename_all(
    meta: &ParseNestedMeta<'_>,
    rename_serialize: &mut Option<RenameRule>,
    rename_deserialize: &mut Option<RenameRule>,
) -> Result<()> {
    if meta.input.peek(syn::Token![=]) {
        let lit = parse_lit_str(meta)?;
        let rule = RenameRule::parse(&lit)?;
        *rename_serialize = Some(rule);
        *rename_deserialize = Some(rule);
        return Ok(());
    }

    meta.parse_nested_meta(|meta| {
        if meta.path.is_ident("serialize") {
            *rename_serialize = Some(RenameRule::parse(&parse_lit_str(&meta)?)?);
        } else if meta.path.is_ident("deserialize") {
            *rename_deserialize = Some(RenameRule::parse(&parse_lit_str(&meta)?)?);
        }

        Ok(())
    })
}

fn parse_default_assignment(meta: &ParseNestedMeta<'_>) -> Result<String> {
    if meta.input.peek(syn::Token![=]) {
        parse_string_assignment(meta)
    } else {
        Ok("__default__".to_owned())
    }
}

fn parse_conversion_assignment(meta: &ParseNestedMeta<'_>) -> Result<ConversionType> {
    let lit = parse_lit_str(meta)?;
    let type_src = lit.value();
    let ty = syn::parse_str::<Type>(&type_src)
        .map_err(|err| syn::Error::new(lit.span(), format!("invalid type literal: {err}")))?;

    Ok(ConversionType { type_src, ty })
}

fn parse_string_assignment(meta: &ParseNestedMeta<'_>) -> Result<String> {
    parse_lit_str(meta).map(|lit| lit.value())
}

fn parse_lit_str(meta: &ParseNestedMeta<'_>) -> Result<LitStr> {
    meta.value()?.parse()
}

fn container_entries(
    type_trait: &syn::Ident,
    attrs: ContainerAttrs,
    conversions: Conversions<'_>,
) -> Vec<AttributeEntry> {
    let mut entries = Vec::new();
    push_opt_string(
        &mut entries,
        "serde:container:rename_serialize",
        &attrs.rename_serialize,
    );
    push_opt_string(
        &mut entries,
        "serde:container:rename_deserialize",
        &attrs.rename_deserialize,
    );
    push_opt_rename_rule(
        &mut entries,
        "serde:container:rename_all_serialize",
        attrs.rename_all_serialize,
    );
    push_opt_rename_rule(
        &mut entries,
        "serde:container:rename_all_deserialize",
        attrs.rename_all_deserialize,
    );
    push_opt_rename_rule(
        &mut entries,
        "serde:container:rename_all_fields_serialize",
        attrs.rename_all_fields_serialize,
    );
    push_opt_rename_rule(
        &mut entries,
        "serde:container:rename_all_fields_deserialize",
        attrs.rename_all_fields_deserialize,
    );
    push_opt_string(&mut entries, "serde:container:tag", &attrs.tag);
    push_opt_string(&mut entries, "serde:container:content", &attrs.content);
    push_bool(&mut entries, "serde:container:untagged", attrs.untagged);
    push_bool(&mut entries, "serde:container:default", attrs.default);
    push_bool(
        &mut entries,
        "serde:container:transparent",
        attrs.transparent,
    );
    push_bool(
        &mut entries,
        "serde:container:deny_unknown_fields",
        attrs.deny_unknown_fields,
    );
    push_opt_conversion(
        &mut entries,
        type_trait,
        "serde:container:from_type_src",
        "serde:container:from_resolved",
        &attrs.from,
        conversions,
    );
    push_opt_conversion(
        &mut entries,
        type_trait,
        "serde:container:try_from_type_src",
        "serde:container:try_from_resolved",
        &attrs.try_from,
        conversions,
    );
    push_opt_conversion(
        &mut entries,
        type_trait,
        "serde:container:into_type_src",
        "serde:container:into_resolved",
        &attrs.into,
        conversions,
    );
    push_bool(
        &mut entries,
        "serde:container:variant_identifier",
        attrs.variant_identifier,
    );
    push_bool(
        &mut entries,
        "serde:container:field_identifier",
        attrs.field_identifier,
    );

    entries
}

fn variant_entries(attrs: VariantAttrs) -> Vec<AttributeEntry> {
    let mut entries = Vec::new();
    push_opt_string(
        &mut entries,
        "serde:variant:rename_serialize",
        &attrs.rename_serialize,
    );
    push_opt_string(
        &mut entries,
        "serde:variant:rename_deserialize",
        &attrs.rename_deserialize,
    );
    push_vec_string(&mut entries, "serde:variant:aliases", &attrs.aliases);
    push_opt_rename_rule(
        &mut entries,
        "serde:variant:rename_all_serialize",
        attrs.rename_all_serialize,
    );
    push_opt_rename_rule(
        &mut entries,
        "serde:variant:rename_all_deserialize",
        attrs.rename_all_deserialize,
    );
    push_bool(
        &mut entries,
        "serde:variant:skip_serializing",
        attrs.skip_serializing,
    );
    push_bool(
        &mut entries,
        "serde:variant:skip_deserializing",
        attrs.skip_deserializing,
    );
    push_bool(
        &mut entries,
        "serde:variant:has_serialize_with",
        attrs.has_serialize_with,
    );
    push_bool(
        &mut entries,
        "serde:variant:has_deserialize_with",
        attrs.has_deserialize_with,
    );
    push_bool(&mut entries, "serde:variant:has_with", attrs.has_with);
    push_bool(&mut entries, "serde:variant:other", attrs.other);
    push_bool(&mut entries, "serde:variant:untagged", attrs.untagged);

    entries
}

fn field_entries(attrs: FieldAttrs) -> Vec<AttributeEntry> {
    let mut entries = Vec::new();
    push_opt_string(
        &mut entries,
        "serde:field:rename_serialize",
        &attrs.rename_serialize,
    );
    push_opt_string(
        &mut entries,
        "serde:field:rename_deserialize",
        &attrs.rename_deserialize,
    );
    push_vec_string(&mut entries, "serde:field:aliases", &attrs.aliases);
    push_bool(&mut entries, "serde:field:default", attrs.default);
    push_bool(&mut entries, "serde:field:flatten", attrs.flatten);
    push_bool(
        &mut entries,
        "serde:field:skip_serializing",
        attrs.skip_serializing,
    );
    push_bool(
        &mut entries,
        "serde:field:skip_deserializing",
        attrs.skip_deserializing,
    );
    push_opt_string(
        &mut entries,
        "serde:field:skip_serializing_if",
        &attrs.skip_serializing_if,
    );
    push_bool(
        &mut entries,
        "serde:field:has_serialize_with",
        attrs.has_serialize_with,
    );
    push_bool(
        &mut entries,
        "serde:field:has_deserialize_with",
        attrs.has_deserialize_with,
    );
    push_bool(&mut entries, "serde:field:has_with", attrs.has_with);

    entries
}

fn push_opt_string(entries: &mut Vec<AttributeEntry>, key: &'static str, value: &Option<String>) {
    if let Some(value) = value {
        entries.push((key, quote!(#value.to_owned())));
    }
}

fn push_vec_string(entries: &mut Vec<AttributeEntry>, key: &'static str, value: &[String]) {
    if value.is_empty() {
        return;
    }

    let value = value.iter().map(|value| quote!(#value.to_owned()));
    // `Vec::from([..])` instead of `vec![..]` keeps the `vec!` box machinery out
    // of every lowered attribute.
    entries.push((key, quote!(::std::vec::Vec::from([#(#value),*]))));
}

fn push_bool(entries: &mut Vec<AttributeEntry>, key: &'static str, value: bool) {
    if value {
        entries.push((key, quote!(true)));
    }
}

fn push_opt_rename_rule(
    entries: &mut Vec<AttributeEntry>,
    key: &'static str,
    value: Option<RenameRule>,
) {
    if let Some(value) = value {
        let value = value.as_str();
        entries.push((key, quote!(#value.to_owned())));
    }
}

fn push_opt_conversion(
    entries: &mut Vec<AttributeEntry>,
    type_trait: &syn::Ident,
    src_key: &'static str,
    resolved_key: &'static str,
    value: &Option<ConversionType>,
    conversions: Conversions<'_>,
) {
    let Some(value) = value else {
        return;
    };

    let type_src = &value.type_src;
    let ty = &value.ty;
    entries.push((src_key, quote!(#type_src.to_owned())));
    let Conversions::Resolve(generics) = conversions else {
        return;
    };

    // A conversion type may mention the container's parameters, as in
    // serde(into = "Vec<T>"). Resolving it directly would bake in whichever
    // instantiation registered first, so it goes through the same
    // declaration/concrete substitution as a field type. A container without
    // parameters needs no resolution.
    let resolve = match generics {
        Some((names, used_generic_types, bounded_params, build)) => {
            super::generics::resolve_ty_expr(names, ty, used_generic_types, bounded_params, build)
                .tokens
        }
        None => quote!(<#ty as #type_trait>::definition(types)),
    };

    entries.push((resolved_key, resolve));
}
