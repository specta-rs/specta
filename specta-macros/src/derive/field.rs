use std::borrow::Cow;

use quote::quote;
use syn::Type;

use crate::derive::attr::deprecated_op;

use super::{
    FIELD_INLINE, FIELD_ISOLATE, FIELD_NULLABLE, FIELD_OPTIONAL, FIELD_SKIP, FIELD_TYPE_OVERRIDE,
    Names,
    bytecode::Op,
    generics::{BuildKind, ResolvedTy, resolve_ty_spec, type_with_inferred_ref_lifetimes},
    r#struct::FieldInfo,
};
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

/// Appends the ops describing a field into `ops`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_field_ops(
    ops: &mut Vec<Op>,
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
    let mut flags = base_flags(field, field_ty);

    if attrs.skip {
        // A skipped field never enters the datatype graph, so its type is not
        // resolved at all.
        ops.push(match name {
            Some(n) => Op::F(n.to_owned(), None, flags),
            None => Op::U(None, flags),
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
                let resolve = Some(quote!(<#ty as #ty_trait>::definition));
                ops.push(match name {
                    Some(n) => Op::F(n.to_owned(), resolve, flags),
                    None => Op::U(resolve, flags),
                });
            }
            ResolvedTy::DeclRoot { decl_ty, slots } => {
                ops.push(Op::FD(
                    name.unwrap_or("").to_owned(),
                    quote!(::std::any::type_name::<#decl_ty>),
                    quote!(<#decl_ty as #ty_trait>::definition),
                    flags,
                    slots,
                ));
            }
        }
    }

    if !attrs.common.doc.is_empty() {
        ops.push(Op::Doc(attrs.common.doc.clone()));
    }
    ops.extend(deprecated_op(attrs.common.deprecated.as_ref()));
    ops.extend(field.runtime_attrs.iter().cloned());
    if attrs.serde_newtype_skip_ignored {
        ops.push(Op::AB("specta:serde_newtype_skip_ignored"));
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
