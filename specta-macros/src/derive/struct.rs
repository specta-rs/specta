use crate::derive::field::{encode_field_plain, field_is_plain, push_field_ops};
use proc_macro2::TokenStream;
use quote::quote;
use syn::{DataStruct, Fields, spanned::Spanned};

use super::{
    Names,
    attr::*,
    generics::{BuildKind, type_has_reference},
    serde::{self, ContainerRuntimeAttrs},
};

/// One field's metadata, decoded once for the whole derive.
///
/// A container with used type parameters encodes its datatype twice — once per
/// concrete instantiation and once as the canonical declaration — and the scan
/// that finds those parameters also has to read `#[specta(skip)]` and
/// `#[specta(type = ...)]`. None of that depends on which build is being emitted,
/// so decoding it in each pass made an attribute-heavy generic container parse
/// the same attributes three times. The lowered `serde:*` metadata is included
/// for the same reason: field-level serde attributes carry no type expressions
/// affected by placeholder rewriting, so both builds emit the identical ops.
pub(crate) struct FieldInfo {
    pub attrs: FieldAttr,
    pub runtime_attrs: Vec<TokenStream>,
    /// The exported name; `None` for a tuple field.
    pub name: Option<String>,
}

/// One variant's metadata, decoded once for the whole derive. See [`FieldInfo`].
pub(crate) struct VariantInfo {
    pub attrs: VariantAttr,
    pub runtime_attrs: Vec<TokenStream>,
    pub name: String,
    pub fields: Vec<FieldInfo>,
}

/// Every item of a container, with its attributes already decoded.
pub(crate) enum ContainerItems {
    Struct(Vec<FieldInfo>),
    Enum(Vec<VariantInfo>),
    Union,
}

/// Decodes the attributes of every field and variant of `data` exactly once.
pub(crate) fn decode_items(
    names: &Names,
    container_attrs: &ContainerAttr,
    data: &syn::Data,
) -> syn::Result<ContainerItems> {
    match data {
        syn::Data::Struct(data) => {
            let mut fields = decode_fields(names, &container_attrs.skip_attrs, &data.fields)?;

            // Serde ignores `#[serde(skip)]` on the sole field of a newtype
            // struct and serializes the bare inner value.
            if matches!(data.fields, Fields::Unnamed(_)) && data.fields.len() == 1 {
                let field = &mut fields[0].attrs;
                if field.serde_skip {
                    field.skip = false;
                    field.serde_newtype_skip_ignored = true;
                }
            }

            Ok(ContainerItems::Struct(fields))
        }
        syn::Data::Enum(data) => {
            let mut variants = Vec::with_capacity(data.variants.len());

            for variant in &data.variants {
                let (variant_attrs, serde_attrs) =
                    VariantAttr::from_syn_attrs(&variant.attrs, &container_attrs.skip_attrs)?;
                let runtime_attrs = serde_attrs
                    .as_ref()
                    .map(|s| serde::variant_attr_entries(names, s))
                    .unwrap_or_default();

                let mut fields =
                    decode_fields(names, &container_attrs.skip_attrs, &variant.fields)?;
                // `#[specta(inline)]` on a variant inlines its first field.
                if variant_attrs.inline
                    && let Some(field) = fields.first_mut()
                {
                    field.attrs.inline = true;
                }

                variants.push(VariantInfo {
                    attrs: variant_attrs,
                    runtime_attrs,
                    name: unraw_raw_ident(&variant.ident),
                    fields,
                });
            }

            Ok(ContainerItems::Enum(variants))
        }
        syn::Data::Union(_) => Ok(ContainerItems::Union),
    }
}

fn decode_fields(
    names: &Names,
    skip_attrs: &[String],
    fields: &Fields,
) -> syn::Result<Vec<FieldInfo>> {
    let mut out = Vec::with_capacity(fields.len());
    for field in fields {
        let (attrs, serde_attrs) = FieldAttr::from_syn_attrs(&field.attrs, skip_attrs)?;
        let name = field.ident.as_ref().map(unraw_raw_ident);
        let runtime_attrs = serde_attrs
            .as_ref()
            .map(|s| serde::field_attr_entries(names, s))
            .unwrap_or_default();

        out.push(FieldInfo {
            attrs,
            runtime_attrs,
            name,
        });
    }
    Ok(out)
}

/// Whether any non-skipped field or override in the container contains a `&T` reference.
pub(crate) fn container_has_reference(
    container_attrs: &ContainerAttr,
    data: &syn::Data,
    items: &ContainerItems,
) -> bool {
    if let Some(ty) = &container_attrs.r#type {
        return type_has_reference(ty);
    }
    if let Some(serde_attrs) = &container_attrs.serde
        && serde_attrs.conversions().any(type_has_reference)
    {
        return true;
    }

    match (data, items) {
        (syn::Data::Struct(data), ContainerItems::Struct(fields)) => {
            data.fields.iter().zip(fields).any(|(f, info)| {
                !info.attrs.skip && type_has_reference(info.attrs.r#type.as_ref().unwrap_or(&f.ty))
            })
        }
        (syn::Data::Enum(data), ContainerItems::Enum(variants)) => {
            data.variants.iter().zip(variants).any(|(v, info)| {
                if info.attrs.skip {
                    return false;
                }
                if let Some(ty) = &info.attrs.r#type {
                    return type_has_reference(ty);
                }
                v.fields.iter().zip(&info.fields).any(|(f, fi)| {
                    !fi.attrs.skip && type_has_reference(fi.attrs.r#type.as_ref().unwrap_or(&f.ty))
                })
            })
        }
        _ => false,
    }
}

/// Encoded struct body, distinguishing fast plain slices from flat `__O::*` bytecode ops.
pub(crate) enum EncodedStruct {
    /// Unit struct with no container attributes.
    UnitPlain,
    /// Plain named struct slice `&[("a", <T as __T>::definition, 0), ...]`.
    NamedPlain(TokenStream),
    /// Plain unnamed struct slice `&[(<T as __T>::definition, 0), ...]`.
    UnnamedPlain(TokenStream),
    /// Flat bytecode ops starting with `Op::SU` / `Op::SN` / `Op::SG`.
    Ops(Vec<TokenStream>),
}

impl EncodedStruct {
    /// Whether this struct's generic `Body` representation needs the `__O` alias.
    pub(crate) fn uses_op(&self) -> bool {
        matches!(self, Self::UnitPlain | Self::Ops(_))
    }

    /// Converts this struct into a `__S::Body::*` expression for generic/inline builds.
    pub(crate) fn into_generic_body(self, names: &Names) -> TokenStream {
        let s = &names.internal;
        let o = &names.op;
        match self {
            Self::UnitPlain => quote!(#s::Body::Ops(&[#o::SU])),
            Self::NamedPlain(slice) => quote!(#s::Body::NP(#slice)),
            Self::UnnamedPlain(slice) => quote!(#s::Body::UP(#slice)),
            Self::Ops(ops) => quote!(#s::Body::Ops(&[#(#ops),*])),
        }
    }
}

/// Encodes a struct into a plain slice when possible, or a flat `Op` bytecode stream.
///
/// `fields` are the decoded field metadata, parallel to `data.fields`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_struct(
    names: &Names,
    container_attrs: &ContainerAttr,
    container_runtime_attrs: &ContainerRuntimeAttrs,
    data: &DataStruct,
    fields: &[FieldInfo],
    used_generic_types: &[&syn::Ident],
    bounded_params: &[&syn::Ident],
    build: BuildKind,
    has_lifetimes: bool,
    force_ops: bool,
) -> syn::Result<EncodedStruct> {
    let o = &names.op;
    let has_container_attrs = !container_runtime_attrs.is_empty();
    let allow_plain = !force_ops && !has_container_attrs;

    if container_attrs.transparent {
        if let Fields::Unit = data.fields {
            return Err(syn::Error::new(
                data.fields.span(),
                "specta: unit structs cannot be transparent",
            ));
        }

        let mut visible = data
            .fields
            .iter()
            .zip(fields)
            .filter(|(_, info)| !info.attrs.skip);

        let (field, info) = visible.next().ok_or_else(|| {
            syn::Error::new(
                data.fields.span(),
                "specta: transparent structs must have exactly one field",
            )
        })?;

        if visible.next().is_some() {
            return Err(syn::Error::new(
                data.fields.span(),
                "specta: transparent structs must have exactly one field",
            ));
        }

        if allow_plain && field_is_plain(info, &field.ty, used_generic_types, bounded_params, build)
        {
            let plain = encode_field_plain(
                names,
                info,
                &field.ty,
                None,
                used_generic_types,
                bounded_params,
                build,
                has_lifetimes,
            );
            return Ok(EncodedStruct::UnnamedPlain(quote!(&[#plain])));
        }

        let mut ops = Vec::with_capacity(
            2 + container_runtime_attrs.static_ops.len()
                + container_runtime_attrs.resolved_ops.len(),
        );
        ops.push(quote!(#o::SG));
        ops.extend(container_runtime_attrs.static_ops.iter().cloned());
        push_field_ops(
            &mut ops,
            names,
            info,
            &field.ty,
            None,
            used_generic_types,
            bounded_params,
            build,
            has_lifetimes,
        );
        push_resolved_container_ops(&mut ops, o, container_runtime_attrs);
        return Ok(EncodedStruct::Ops(ops));
    }

    match &data.fields {
        Fields::Unit => {
            if allow_plain {
                Ok(EncodedStruct::UnitPlain)
            } else {
                let mut ops = Vec::with_capacity(
                    1 + container_runtime_attrs.static_ops.len()
                        + container_runtime_attrs.resolved_ops.len(),
                );
                ops.push(quote!(#o::SU));
                ops.extend(container_runtime_attrs.static_ops.iter().cloned());
                ops.extend(container_runtime_attrs.resolved_ops.iter().cloned());
                Ok(EncodedStruct::Ops(ops))
            }
        }
        Fields::Named(_) => {
            let all_plain = allow_plain
                && data.fields.iter().zip(fields).all(|(f, info)| {
                    field_is_plain(info, &f.ty, used_generic_types, bounded_params, build)
                });
            if all_plain {
                let mut items = Vec::with_capacity(fields.len());
                for (field, info) in data.fields.iter().zip(fields) {
                    let field_name = info.name.as_deref().ok_or_else(|| {
                        syn::Error::new(field.span(), "specta: named field must have an identifier")
                    })?;
                    items.push(encode_field_plain(
                        names,
                        info,
                        &field.ty,
                        Some(field_name),
                        used_generic_types,
                        bounded_params,
                        build,
                        has_lifetimes,
                    ));
                }
                Ok(EncodedStruct::NamedPlain(quote!(&[#(#items),*])))
            } else {
                let mut ops = Vec::with_capacity(
                    1 + fields.len()
                        + container_runtime_attrs.static_ops.len()
                        + container_runtime_attrs.resolved_ops.len(),
                );
                ops.push(quote!(#o::SN));
                ops.extend(container_runtime_attrs.static_ops.iter().cloned());
                for (field, info) in data.fields.iter().zip(fields) {
                    let field_name = info.name.as_deref().ok_or_else(|| {
                        syn::Error::new(field.span(), "specta: named field must have an identifier")
                    })?;
                    push_field_ops(
                        &mut ops,
                        names,
                        info,
                        &field.ty,
                        Some(field_name),
                        used_generic_types,
                        bounded_params,
                        build,
                        has_lifetimes,
                    );
                }
                push_resolved_container_ops(&mut ops, o, container_runtime_attrs);
                Ok(EncodedStruct::Ops(ops))
            }
        }
        Fields::Unnamed(_) => {
            let all_plain = allow_plain
                && data.fields.iter().zip(fields).all(|(f, info)| {
                    field_is_plain(info, &f.ty, used_generic_types, bounded_params, build)
                });
            if all_plain {
                let mut items = Vec::with_capacity(fields.len());
                for (field, info) in data.fields.iter().zip(fields) {
                    items.push(encode_field_plain(
                        names,
                        info,
                        &field.ty,
                        None,
                        used_generic_types,
                        bounded_params,
                        build,
                        has_lifetimes,
                    ));
                }
                Ok(EncodedStruct::UnnamedPlain(quote!(&[#(#items),*])))
            } else {
                let mut ops = Vec::with_capacity(
                    1 + fields.len()
                        + container_runtime_attrs.static_ops.len()
                        + container_runtime_attrs.resolved_ops.len(),
                );
                ops.push(quote!(#o::SG));
                ops.extend(container_runtime_attrs.static_ops.iter().cloned());
                for (field, info) in data.fields.iter().zip(fields) {
                    push_field_ops(
                        &mut ops,
                        names,
                        info,
                        &field.ty,
                        None,
                        used_generic_types,
                        bounded_params,
                        build,
                        has_lifetimes,
                    );
                }
                push_resolved_container_ops(&mut ops, o, container_runtime_attrs);
                Ok(EncodedStruct::Ops(ops))
            }
        }
    }
}

pub(crate) fn push_resolved_container_ops(
    ops: &mut Vec<TokenStream>,
    o: &syn::Ident,
    container_runtime_attrs: &ContainerRuntimeAttrs,
) {
    if !container_runtime_attrs.resolved_ops.is_empty() {
        ops.push(quote!(#o::C));
        ops.extend(container_runtime_attrs.resolved_ops.iter().cloned());
    }
}
