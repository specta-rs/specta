//! Lowering of `#[serde(...)]` container, variant, and field attributes into
//! inert `serde:*` runtime attributes.
//!
//! This is deliberately unconditional. The parsed attributes are just strings
//! and the derive never interprets them, so gating this behind a Cargo feature
//! only made the recorded metadata depend on graph-wide feature unification: a
//! consumer of `specta` + `derive` + an exporter that never depended on
//! `specta-serde` silently lost every `rename`/`rename_all`/`untagged`
//! attribute. Interpretation stays in `specta-serde`. See
//! <https://github.com/specta-rs/specta/issues/590>.

use syn::{Attribute, LitStr, Meta, Result, Type, meta::ParseNestedMeta};

use super::{
    GenericsContext, Names,
    attr::parse::is_attr_skipped,
    bytecode::Op,
    generics::{ResolvedTy, resolve_ty_spec},
};

#[derive(Clone)]
pub(crate) struct ConversionType {
    pub(crate) type_src: String,
    pub(crate) ty: Type,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub(crate) enum RenameRule {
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
pub(crate) struct ContainerAttrs {
    pub(crate) rename_serialize: Option<String>,
    pub(crate) rename_deserialize: Option<String>,
    pub(crate) rename_all_serialize: Option<RenameRule>,
    pub(crate) rename_all_deserialize: Option<RenameRule>,
    pub(crate) rename_all_fields_serialize: Option<RenameRule>,
    pub(crate) rename_all_fields_deserialize: Option<RenameRule>,
    pub(crate) tag: Option<String>,
    pub(crate) content: Option<String>,
    pub(crate) untagged: bool,
    pub(crate) default: bool,
    pub(crate) transparent: bool,
    pub(crate) deny_unknown_fields: bool,
    pub(crate) from: Option<ConversionType>,
    pub(crate) try_from: Option<ConversionType>,
    pub(crate) into: Option<ConversionType>,
    pub(crate) variant_identifier: bool,
    pub(crate) field_identifier: bool,
}

impl ContainerAttrs {
    /// The `Type`s named by a container's serde `from`/`try_from`/`into` attributes.
    ///
    /// The derive scans them exactly like a field type, because a conversion can name
    /// a type parameter that no exported field mentions — `#[serde(into = "Vec<T>")]`
    /// on a container whose only field holding `T` is skipped. That parameter still
    /// needs a `Type` bound and an entry in the declaration's generic list.
    pub(crate) fn conversions(&self) -> impl Iterator<Item = &Type> {
        [
            self.from.as_ref(),
            self.try_from.as_ref(),
            self.into.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(|c| &c.ty)
    }

    pub(crate) fn has_conversions(&self) -> bool {
        self.from.is_some() || self.try_from.is_some() || self.into.is_some()
    }
}

#[derive(Default)]
pub(crate) struct VariantAttrs {
    pub(crate) rename_serialize: Option<String>,
    pub(crate) rename_deserialize: Option<String>,
    pub(crate) aliases: Vec<String>,
    pub(crate) rename_all_serialize: Option<RenameRule>,
    pub(crate) rename_all_deserialize: Option<RenameRule>,
    pub(crate) skip: bool,
    pub(crate) skip_serializing: bool,
    pub(crate) skip_deserializing: bool,
    pub(crate) has_serialize_with: bool,
    pub(crate) has_deserialize_with: bool,
    pub(crate) has_with: bool,
    pub(crate) other: bool,
    pub(crate) untagged: bool,
}

#[derive(Default)]
pub(crate) struct FieldAttrs {
    pub(crate) rename_serialize: Option<String>,
    pub(crate) rename_deserialize: Option<String>,
    pub(crate) aliases: Vec<String>,
    pub(crate) default: bool,
    pub(crate) flatten: bool,
    pub(crate) skip: bool,
    pub(crate) skip_serializing: bool,
    pub(crate) skip_deserializing: bool,
    pub(crate) skip_serializing_if: Option<String>,
    pub(crate) has_serialize_with: bool,
    pub(crate) has_deserialize_with: bool,
    pub(crate) has_with: bool,
}

/// How a container's serde `from`/`try_from`/`into` types are recorded.
#[derive(Copy, Clone)]
pub(crate) enum Conversions<'a> {
    /// Record the type as written and its resolved `DataType`.
    Resolve(Option<GenericsContext<'a>>),
    /// Record only the type as written.
    ///
    /// Used when `#[specta(type = ...)]` replaced the container's shape: the
    /// override fixes the wire shape, so a conversion cannot change it, and
    /// resolving the type would register it and export a declaration nothing
    /// references.
    SourceOnly,
}

pub(crate) fn parse_container_attrs(
    attrs: &[Attribute],
    skip_attrs: &[String],
) -> Result<Option<ContainerAttrs>> {
    let mut parsed = ContainerAttrs::default();
    let mut found = false;

    for attr in attrs {
        if !is_serde_attr(attr) || is_attr_skipped(attr, skip_attrs) {
            continue;
        }
        let Meta::List(list) = &attr.meta else {
            continue;
        };

        found = true;
        list.parse_nested_meta(|meta| parse_container_meta(&mut parsed, meta))?;
    }

    Ok(found.then_some(parsed))
}

pub(crate) fn parse_variant_attr(
    target: &mut Option<VariantAttrs>,
    attr: &Attribute,
) -> Result<()> {
    let Meta::List(list) = &attr.meta else {
        return Ok(());
    };
    let parsed = target.get_or_insert_with(VariantAttrs::default);
    list.parse_nested_meta(|meta| parse_variant_meta(parsed, meta))
}

pub(crate) fn parse_field_attr(target: &mut Option<FieldAttrs>, attr: &Attribute) -> Result<()> {
    let Meta::List(list) = &attr.meta else {
        return Ok(());
    };
    let parsed = target.get_or_insert_with(FieldAttrs::default);
    list.parse_nested_meta(|meta| parse_field_meta(parsed, meta))
}

fn parse_container_meta(target: &mut ContainerAttrs, meta: ParseNestedMeta<'_>) -> Result<()> {
    let key = meta_key(&meta.path);
    if key.as_deref() == Some("rename") {
        parse_rename(
            &meta,
            &mut target.rename_serialize,
            &mut target.rename_deserialize,
        )?;
    } else if key.as_deref() == Some("rename_all") {
        parse_rename_all(
            &meta,
            &mut target.rename_all_serialize,
            &mut target.rename_all_deserialize,
        )?;
    } else if key.as_deref() == Some("rename_all_fields") {
        parse_rename_all(
            &meta,
            &mut target.rename_all_fields_serialize,
            &mut target.rename_all_fields_deserialize,
        )?;
    } else if key.as_deref() == Some("tag") {
        target.tag = Some(parse_string_assignment(&meta)?);
    } else if key.as_deref() == Some("content") {
        target.content = Some(parse_string_assignment(&meta)?);
    } else if key.as_deref() == Some("untagged") {
        target.untagged = true;
    } else if key.as_deref() == Some("default") {
        parse_default_assignment(&meta)?;
        target.default = true;
    } else if key.as_deref() == Some("transparent") {
        target.transparent = true;
    } else if key.as_deref() == Some("deny_unknown_fields") {
        target.deny_unknown_fields = true;
    } else if key.as_deref() == Some("from") {
        target.from = Some(parse_conversion_assignment(&meta)?);
    } else if key.as_deref() == Some("try_from") {
        target.try_from = Some(parse_conversion_assignment(&meta)?);
    } else if key.as_deref() == Some("into") {
        target.into = Some(parse_conversion_assignment(&meta)?);
    } else if key.as_deref() == Some("variant_identifier") {
        target.variant_identifier = true;
    } else if key.as_deref() == Some("field_identifier") {
        target.field_identifier = true;
    } else {
        skip_unknown_meta(&meta)?;
    }

    Ok(())
}

fn parse_variant_meta(target: &mut VariantAttrs, meta: ParseNestedMeta<'_>) -> Result<()> {
    let key = meta_key(&meta.path);
    if key.as_deref() == Some("rename") {
        parse_rename(
            &meta,
            &mut target.rename_serialize,
            &mut target.rename_deserialize,
        )?;
    } else if key.as_deref() == Some("alias") {
        target.aliases.push(parse_string_assignment(&meta)?);
    } else if key.as_deref() == Some("rename_all") {
        parse_rename_all(
            &meta,
            &mut target.rename_all_serialize,
            &mut target.rename_all_deserialize,
        )?;
    } else if key.as_deref() == Some("skip") {
        target.skip = true;
        target.skip_serializing = true;
        target.skip_deserializing = true;
    } else if key.as_deref() == Some("skip_serializing") {
        target.skip_serializing = true;
    } else if key.as_deref() == Some("skip_deserializing") {
        target.skip_deserializing = true;
    } else if key.as_deref() == Some("serialize_with") {
        target.has_serialize_with = true;
        parse_string_assignment(&meta)?;
    } else if key.as_deref() == Some("deserialize_with") {
        target.has_deserialize_with = true;
        parse_string_assignment(&meta)?;
    } else if key.as_deref() == Some("with") {
        target.has_with = true;
        parse_string_assignment(&meta)?;
    } else if key.as_deref() == Some("other") {
        target.other = true;
    } else if key.as_deref() == Some("untagged") {
        target.untagged = true;
    } else {
        skip_unknown_meta(&meta)?;
    }

    Ok(())
}

fn parse_field_meta(target: &mut FieldAttrs, meta: ParseNestedMeta<'_>) -> Result<()> {
    let key = meta_key(&meta.path);
    if key.as_deref() == Some("rename") {
        parse_rename(
            &meta,
            &mut target.rename_serialize,
            &mut target.rename_deserialize,
        )?;
    } else if key.as_deref() == Some("alias") {
        target.aliases.push(parse_string_assignment(&meta)?);
    } else if key.as_deref() == Some("default") {
        parse_default_assignment(&meta)?;
        target.default = true;
    } else if key.as_deref() == Some("flatten") {
        target.flatten = true;
    } else if key.as_deref() == Some("skip") {
        target.skip = true;
        target.skip_serializing = true;
        target.skip_deserializing = true;
    } else if key.as_deref() == Some("skip_serializing") {
        target.skip_serializing = true;
    } else if key.as_deref() == Some("skip_deserializing") {
        target.skip_deserializing = true;
    } else if key.as_deref() == Some("skip_serializing_if") {
        target.skip_serializing_if = Some(parse_string_assignment(&meta)?);
    } else if key.as_deref() == Some("serialize_with") {
        target.has_serialize_with = true;
        parse_string_assignment(&meta)?;
    } else if key.as_deref() == Some("deserialize_with") {
        target.has_deserialize_with = true;
        parse_string_assignment(&meta)?;
    } else if key.as_deref() == Some("with") {
        target.has_with = true;
        parse_string_assignment(&meta)?;
    } else {
        skip_unknown_meta(&meta)?;
    }

    Ok(())
}

/// A nested meta item's name, formatted once.
///
/// Inside a proc macro, comparing a `proc_macro2::Ident` with a string formats
/// the ident into a new `String` every time, so matching a chain of names one
/// `is_ident` at a time allocated once per candidate.
fn meta_key(path: &syn::Path) -> Option<String> {
    path.get_ident().map(ToString::to_string)
}

fn is_serde_attr(attr: &Attribute) -> bool {
    meta_key(attr.path()).as_deref() == Some("serde")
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
        let key = meta_key(&meta.path);
        if key.as_deref() == Some("serialize") {
            *rename_serialize = Some(parse_string_assignment(&meta)?);
        } else if key.as_deref() == Some("deserialize") {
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
        let key = meta_key(&meta.path);
        if key.as_deref() == Some("serialize") {
            *rename_serialize = Some(RenameRule::parse(&parse_lit_str(&meta)?)?);
        } else if key.as_deref() == Some("deserialize") {
            *rename_deserialize = Some(RenameRule::parse(&parse_lit_str(&meta)?)?);
        }

        Ok(())
    })
}

fn parse_default_assignment(meta: &ParseNestedMeta<'_>) -> Result<()> {
    if meta.input.peek(syn::Token![=]) {
        let _ = parse_lit_str(meta)?;
    }
    Ok(())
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

/// Container serde attribute ops split into static metadata ops (safe to emit right
/// after the body header) and type-resolving conversion ops (emitted after fields/variants).
#[derive(Default)]
pub(crate) struct ContainerRuntimeAttrs {
    pub(crate) static_ops: Vec<Op>,
    pub(crate) resolved_ops: Vec<Op>,
}

/// Lowers already-parsed container serde attributes into attribute ops.
pub(crate) fn container_attr_entries(
    names: &Names,
    attrs: &ContainerAttrs,
    conversions: Conversions<'_>,
) -> ContainerRuntimeAttrs {
    let mut static_ops = Vec::new();
    let mut resolved_ops = Vec::new();
    push_str_pair(
        &mut static_ops,
        "serde:container:rename_serialize",
        "serde:container:rename_deserialize",
        attrs.rename_serialize.as_deref(),
        attrs.rename_deserialize.as_deref(),
    );
    push_rule_pair(
        &mut static_ops,
        "serde:container:rename_all_serialize",
        "serde:container:rename_all_deserialize",
        attrs.rename_all_serialize,
        attrs.rename_all_deserialize,
    );
    push_rule_pair(
        &mut static_ops,
        "serde:container:rename_all_fields_serialize",
        "serde:container:rename_all_fields_deserialize",
        attrs.rename_all_fields_serialize,
        attrs.rename_all_fields_deserialize,
    );
    push_opt_str(&mut static_ops, "serde:container:tag", attrs.tag.as_deref());
    push_opt_str(
        &mut static_ops,
        "serde:container:content",
        attrs.content.as_deref(),
    );
    push_bool(&mut static_ops, "serde:container:untagged", attrs.untagged);
    push_bool(&mut static_ops, "serde:container:default", attrs.default);
    push_bool(
        &mut static_ops,
        "serde:container:transparent",
        attrs.transparent,
    );
    push_bool(
        &mut static_ops,
        "serde:container:deny_unknown_fields",
        attrs.deny_unknown_fields,
    );
    push_opt_conversion(
        &mut static_ops,
        &mut resolved_ops,
        names,
        "serde:container:from_type_src",
        "serde:container:from_resolved",
        attrs.from.as_ref(),
        conversions,
    );
    push_opt_conversion(
        &mut static_ops,
        &mut resolved_ops,
        names,
        "serde:container:try_from_type_src",
        "serde:container:try_from_resolved",
        attrs.try_from.as_ref(),
        conversions,
    );
    push_opt_conversion(
        &mut static_ops,
        &mut resolved_ops,
        names,
        "serde:container:into_type_src",
        "serde:container:into_resolved",
        attrs.into.as_ref(),
        conversions,
    );
    push_bool(
        &mut static_ops,
        "serde:container:variant_identifier",
        attrs.variant_identifier,
    );
    push_bool(
        &mut static_ops,
        "serde:container:field_identifier",
        attrs.field_identifier,
    );

    ContainerRuntimeAttrs {
        static_ops,
        resolved_ops,
    }
}

/// Lowers already-parsed variant serde attributes into attribute ops.
pub(crate) fn variant_attr_entries(attrs: &VariantAttrs) -> Vec<Op> {
    let mut entries = Vec::new();
    push_str_pair(
        &mut entries,
        "serde:variant:rename_serialize",
        "serde:variant:rename_deserialize",
        attrs.rename_serialize.as_deref(),
        attrs.rename_deserialize.as_deref(),
    );
    push_vec_str(&mut entries, "serde:variant:aliases", &attrs.aliases);
    push_rule_pair(
        &mut entries,
        "serde:variant:rename_all_serialize",
        "serde:variant:rename_all_deserialize",
        attrs.rename_all_serialize,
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

/// Lowers already-parsed field serde attributes into attribute ops.
pub(crate) fn field_attr_entries(attrs: &FieldAttrs) -> Vec<Op> {
    let mut entries = Vec::new();
    push_str_pair(
        &mut entries,
        "serde:field:rename_serialize",
        "serde:field:rename_deserialize",
        attrs.rename_serialize.as_deref(),
        attrs.rename_deserialize.as_deref(),
    );
    push_vec_str(&mut entries, "serde:field:aliases", &attrs.aliases);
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
    push_opt_str(
        &mut entries,
        "serde:field:skip_serializing_if",
        attrs.skip_serializing_if.as_deref(),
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

fn push_str_pair(
    entries: &mut Vec<Op>,
    ser_key: &'static str,
    de_key: &'static str,
    ser: Option<&str>,
    de: Option<&str>,
) {
    match (ser, de) {
        (Some(a), Some(b)) if a == b => entries.push(Op::AS2(ser_key, de_key, a.to_owned())),
        (ser, de) => {
            push_opt_str(entries, ser_key, ser);
            push_opt_str(entries, de_key, de);
        }
    }
}

fn push_rule_pair(
    entries: &mut Vec<Op>,
    ser_key: &'static str,
    de_key: &'static str,
    ser: Option<RenameRule>,
    de: Option<RenameRule>,
) {
    push_str_pair(
        entries,
        ser_key,
        de_key,
        ser.map(RenameRule::as_str),
        de.map(RenameRule::as_str),
    );
}

fn push_opt_str(entries: &mut Vec<Op>, key: &'static str, value: Option<&str>) {
    if let Some(value) = value {
        entries.push(Op::AS(key, value.to_owned()));
    }
}

fn push_vec_str(entries: &mut Vec<Op>, key: &'static str, values: &[String]) {
    if !values.is_empty() {
        entries.push(Op::AL(key, values.to_vec()));
    }
}

fn push_bool(entries: &mut Vec<Op>, key: &'static str, value: bool) {
    if value {
        entries.push(Op::AB(key));
    }
}

fn push_opt_conversion(
    static_ops: &mut Vec<Op>,
    resolved_ops: &mut Vec<Op>,
    names: &Names,
    src_key: &'static str,
    resolved_key: &'static str,
    value: Option<&ConversionType>,
    conversions: Conversions<'_>,
) {
    let Some(value) = value else {
        return;
    };

    static_ops.push(Op::AS(src_key, value.type_src.clone()));

    let Conversions::Resolve(generics) = conversions else {
        return;
    };

    // A conversion type may mention the container's parameters, as in
    // `serde(into = "Vec<T>")`. Resolving it directly would bake in whichever
    // instantiation registered first, so it goes through the same
    // declaration/concrete substitution as a field type. A container without
    // parameters needs no resolution.
    let entry = match generics {
        Some((used_generic_types, bounded_params, build)) => {
            match resolve_ty_spec(names, &value.ty, used_generic_types, bounded_params, build) {
                ResolvedTy::Plain { ty, isolate } => {
                    if isolate {
                        Op::ATI(resolved_key, ty)
                    } else {
                        Op::AT(resolved_key, ty)
                    }
                }
                ResolvedTy::DeclRoot { decl_ty, slots } => {
                    if slots.is_empty() {
                        Op::ATR(resolved_key, decl_ty.clone(), decl_ty)
                    } else {
                        Op::ATS(resolved_key, decl_ty.clone(), decl_ty, slots)
                    }
                }
            }
        }
        None => Op::AT(resolved_key, value.ty.clone()),
    };

    resolved_ops.push(entry);
}
