use std::borrow::Cow;

use proc_macro2::{Literal, TokenStream};
use quote::quote;
use syn::Type;

use crate::derive::attr::deprecated_op_tokens;

use super::{
    FIELD_INLINE, FIELD_ISOLATE, FIELD_NULLABLE, FIELD_OPTIONAL, FIELD_SKIP, FIELD_TYPE_OVERRIDE,
    Names,
    generics::{
        BuildKind, ResolvedTy, TypeScan, bare_param, pack_placeholder_name, resolve_ty_spec,
        type_with_inferred_ref_lifetimes,
    },
    r#struct::FieldInfo,
};

/// Whether `field` carries no docs, deprecation, or extra runtime attributes.
pub(crate) fn field_has_no_rich_meta(field: &FieldInfo) -> bool {
    field.attrs.common.doc.is_empty()
        && field.attrs.common.deprecated.is_none()
        && field.runtime_attrs.is_empty()
        && !field.attrs.serde_newtype_skip_ignored
}

/// Whether `field` can be lowered into a plain tuple (`(&str, fn, u8)` or `(fn, u8)`).
pub(crate) fn field_is_plain(
    field: &FieldInfo,
    field_ty: &Type,
    used_generic_types: &[&syn::Ident],
    bounded_params: &[&syn::Ident],
    build: BuildKind,
) -> bool {
    if !field_has_no_rich_meta(field) {
        return false;
    }
    if build == BuildKind::Concrete || used_generic_types.is_empty() || field.attrs.skip {
        return true;
    }

    let ty = field.attrs.r#type.as_ref().unwrap_or(field_ty);
    if bare_param(ty, used_generic_types)
        .is_some_and(|ident| pack_placeholder_name(&ident.to_string()).is_some())
    {
        return true;
    }

    let scan = TypeScan::of(ty, used_generic_types);
    if scan.mentions_nothing() {
        return true;
    }
    if scan.opaque {
        return false;
    }
    scan.mentioned()
        .iter()
        .all(|ident| !bounded_params.contains(ident))
}

fn base_flags(field: &FieldInfo, field_ty: &Type) -> u8 {
    let attrs = &field.attrs;
    let mut flags: u8 = 0;
    // Checked on the *declared* Rust type, never the `#[specta(type = ...)]`
    // override: serde only ever sees the real field type, so the override must
    // not influence serde-behavioral markers.
    //
    // Whether a field was declared as `Option<T>` matters to consumers beyond
    // the exported datatype: e.g. serde deserializes a missing value into an
    // `Option` as `None` (both for skipped fields and for newtype enum payloads)
    // while other types have stricter requirements. Record it syntactically --
    // for symmetric `#[serde(skip)]` the type never even enters the datatype
    // graph, and elsewhere the exported datatype may be overridden
    // (`#[specta(type = ...)]`), so the real syntax is the only reliable source.
    if is_option_type(field_ty) {
        flags |= FIELD_NULLABLE;
    }
    if attrs.optional {
        flags |= FIELD_OPTIONAL;
    }
    if attrs.inline {
        flags |= FIELD_INLINE;
    }
    if attrs.r#type.is_some() {
        flags |= FIELD_TYPE_OVERRIDE;
    }
    if attrs.skip {
        flags |= FIELD_SKIP;
    }
    flags
}

fn effective_field_ty<'a>(
    field: &'a FieldInfo,
    field_ty: &'a Type,
    has_lifetimes: bool,
) -> Cow<'a, Type> {
    if let Some(override_ty) = &field.attrs.r#type {
        type_with_inferred_ref_lifetimes(override_ty)
    } else if has_lifetimes {
        type_with_inferred_ref_lifetimes(field_ty)
    } else {
        Cow::Borrowed(field_ty)
    }
}

/// Encodes a field known to be plain into `("name", <T as __T>::definition, flags)`
/// or `(<T as __T>::definition, flags)`.
pub(crate) fn encode_field_plain(
    names: &Names,
    field: &FieldInfo,
    field_ty: &Type,
    name: Option<&str>,
    used_generic_types: &[&syn::Ident],
    bounded_params: &[&syn::Ident],
    build: BuildKind,
    has_lifetimes: bool,
) -> TokenStream {
    let ty_trait = &names.ty;
    let s = &names.internal;
    let mut flags = base_flags(field, field_ty);

    if field.attrs.skip {
        // A skipped field never enters the datatype graph, so its type is not
        // resolved at all.
        let flags_lit = Literal::u8_unsuffixed(flags);
        return match name {
            Some(n) => quote!((#n, #s::skip, #flags_lit)),
            None => quote!((#s::skip, #flags_lit)),
        };
    }

    let effective_ty = effective_field_ty(field, field_ty, has_lifetimes);
    let ResolvedTy::Plain { ty, isolate } = resolve_ty_spec(
        names,
        &effective_ty,
        used_generic_types,
        bounded_params,
        build,
    ) else {
        unreachable!("field_is_plain guarantees ResolvedTy::Plain");
    };

    if isolate {
        flags |= FIELD_ISOLATE;
    }
    let flags_lit = Literal::u8_unsuffixed(flags);
    match name {
        Some(n) => quote!((#n, <#ty as #ty_trait>::definition, #flags_lit)),
        None => quote!((<#ty as #ty_trait>::definition, #flags_lit)),
    }
}

/// Appends flat `#o::*` bytecode ops for a field into `ops`.
pub(crate) fn push_field_ops(
    ops: &mut Vec<TokenStream>,
    names: &Names,
    field: &FieldInfo,
    field_ty: &Type,
    name: Option<&str>,
    used_generic_types: &[&syn::Ident],
    bounded_params: &[&syn::Ident],
    build: BuildKind,
    has_lifetimes: bool,
) {
    let attrs = &field.attrs;
    let ty_trait = &names.ty;
    let s = &names.internal;
    let o = &names.op;
    let mut flags = base_flags(field, field_ty);

    if attrs.skip {
        // A skipped field never enters the datatype graph, so its type is not
        // resolved at all.
        let flags_lit = Literal::u8_unsuffixed(flags);
        ops.push(match name {
            Some(n) => quote!(#o::F(#n, #s::skip, #flags_lit)),
            None => quote!(#o::U(#s::skip, #flags_lit)),
        });
    } else {
        let effective_ty = effective_field_ty(field, field_ty, has_lifetimes);
        match resolve_ty_spec(
            names,
            &effective_ty,
            used_generic_types,
            bounded_params,
            build,
        ) {
            ResolvedTy::Plain { ty, isolate } => {
                if isolate {
                    flags |= FIELD_ISOLATE;
                }
                let flags_lit = Literal::u8_unsuffixed(flags);
                ops.push(match name {
                    Some(n) => quote!(#o::F(#n, <#ty as #ty_trait>::definition, #flags_lit)),
                    None => quote!(#o::U(<#ty as #ty_trait>::definition, #flags_lit)),
                });
            }
            ResolvedTy::DeclRoot { decl_ty, slots } => {
                let flags_lit = Literal::u8_unsuffixed(flags);
                let field_name = name.unwrap_or("");
                ops.push(quote!(#o::FD(
                    #field_name,
                    ::std::any::type_name::<#decl_ty>,
                    <#decl_ty as #ty_trait>::definition,
                    #flags_lit,
                    &[#(#slots),*],
                )));
            }
        }
    }

    if !attrs.common.doc.is_empty() {
        let docs = &attrs.common.doc;
        ops.push(quote!(#o::Doc(#docs)));
    }
    if let Some(dep) = deprecated_op_tokens(o, attrs.common.deprecated.as_ref()) {
        ops.push(dep);
    }
    ops.extend(field.runtime_attrs.iter().cloned());
    if attrs.serde_newtype_skip_ignored {
        ops.push(quote!(#o::AB("specta:serde_newtype_skip_ignored")));
    }
}

/// Whether a type is syntactically the standard `Option<T>`.
///
/// A bare single-segment `Option` is assumed to be the prelude's (a local
/// type shadowing it is the accepted false-positive tradeoff of syntactic
/// detection). Multi-segment paths only match the real
/// `std::option::Option`/`core::option::Option` spellings -- a user-defined
/// path that merely ends in `Option` (e.g. `wire::Option<T>`) gets none of
/// serde's `Option` special-casing and must not match. Aliases of `Option`
/// are not detectable and conservatively treated as non-`Option`.
fn is_option_type(ty: &Type) -> bool {
    match ty {
        Type::Path(path) => {
            let segments = &path.path.segments;
            match segments.len() {
                1 => segments[0].ident == "Option",
                3 => {
                    (segments[0].ident == "std" || segments[0].ident == "core")
                        && segments[1].ident == "option"
                        && segments[2].ident == "Option"
                }
                _ => false,
            }
        }
        Type::Group(group) => is_option_type(&group.elem),
        Type::Paren(paren) => is_option_type(&paren.elem),
        _ => false,
    }
}
