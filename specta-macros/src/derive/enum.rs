use quote::quote;
use syn::{DataEnum, Fields, spanned::Spanned};

use super::{
    FIELD_ISOLATE, FIELD_SKIP, Names, VARIANT_SKIP, VARIANT_TYPE_OVERRIDE,
    attr::*,
    bytecode::Op,
    field::push_field_ops,
    generics::{BuildKind, ResolvedTy, resolve_ty_spec, type_with_inferred_ref_lifetimes},
    serde::ContainerRuntimeAttrs,
    r#struct::{VariantInfo, push_resolved_container_ops},
};

/// Encodes an enum into its body ops, starting with `E`.
///
/// `variants` are the decoded variant metadata, parallel to `data.variants`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_enum_ops(
    names: &Names,
    container_attrs: &ContainerAttr,
    container_runtime_attrs: &ContainerRuntimeAttrs,
    data: &DataEnum,
    variants: &[VariantInfo],
    used_generic_types: &[&syn::Ident],
    bounded_params: &[&syn::Ident],
    build: BuildKind,
    has_lifetimes: bool,
) -> syn::Result<Vec<Op>> {
    if container_attrs.transparent {
        return Err(syn::Error::new(
            data.enum_token.span(),
            "#[specta(transparent)] is not allowed on an enum",
        ));
    }

    let ty_trait = &names.ty;
    let mut ops = Vec::with_capacity(
        1 + variants.len() * 3
            + container_runtime_attrs.static_ops.len()
            + container_runtime_attrs.resolved_ops.len(),
    );

    ops.push(Op::E);
    ops.extend(container_runtime_attrs.static_ops.iter().cloned());

    for (variant, info) in data.variants.iter().zip(variants) {
        let attrs = &info.attrs;
        let name = &info.name;

        let mut vflags: u8 = 0;
        if attrs.skip {
            vflags |= VARIANT_SKIP;
        }
        if attrs.r#type.is_some() {
            vflags |= VARIANT_TYPE_OVERRIDE;
        }
        let name = name.clone();
        let header = if attrs.r#type.is_some() {
            Op::VU(name, vflags)
        } else {
            match &variant.fields {
                Fields::Unit => Op::V(name, vflags),
                Fields::Unnamed(_) => Op::VU(name, vflags),
                Fields::Named(_) => Op::VN(name, vflags),
            }
        };
        ops.push(header);

        if !attrs.common.doc.is_empty() {
            ops.push(Op::Doc(attrs.common.doc.clone()));
        }
        ops.extend(deprecated_op(attrs.common.deprecated.as_ref()));
        ops.extend(info.runtime_attrs.iter().cloned());

        if attrs.skip {
            // A skipped variant is not exported, so resolving its override would add
            // an unnecessary `Type` bound to the container. It still keeps the Rust
            // field layout with untyped fields, because Serde may serialize that
            // payload even when Specta hides it, and specta-serde reads the layout to
            // recognise the wire shape.
            match &variant.fields {
                Fields::Unit => {}
                Fields::Unnamed(_) => {
                    for _ in &info.fields {
                        ops.push(Op::U(None, FIELD_SKIP));
                    }
                }
                Fields::Named(_) => {
                    for f in &info.fields {
                        let fname = f.name.as_deref().unwrap_or("").to_owned();
                        ops.push(Op::F(fname, None, FIELD_SKIP));
                    }
                }
            }
        } else if let Some(ref variant_ty) = attrs.r#type {
            let variant_ty = type_with_inferred_ref_lifetimes(variant_ty);
            match resolve_ty_spec(
                names,
                &variant_ty,
                used_generic_types,
                bounded_params,
                build,
            ) {
                ResolvedTy::Plain { ty, isolate } => {
                    let flag = if isolate { FIELD_ISOLATE } else { 0 };
                    ops.push(Op::U(Some(quote!(<#ty as #ty_trait>::definition)), flag));
                }
                ResolvedTy::DeclRoot { decl_ty, slots } => {
                    ops.push(Op::FD(
                        String::new(),
                        quote!(::std::any::type_name::<#decl_ty>),
                        quote!(<#decl_ty as #ty_trait>::definition),
                        0,
                        slots,
                    ));
                }
            }
        } else {
            match &variant.fields {
                Fields::Unit => {}
                Fields::Unnamed(fields) => {
                    for (f, fi) in fields.unnamed.iter().zip(&info.fields) {
                        push_field_ops(
                            &mut ops,
                            names,
                            fi,
                            &f.ty,
                            None,
                            used_generic_types,
                            bounded_params,
                            build,
                            has_lifetimes,
                        );
                    }
                }
                Fields::Named(fields) => {
                    for (field, field_info) in fields.named.iter().zip(&info.fields) {
                        let field_name = field_info.name.as_deref().ok_or_else(|| {
                            syn::Error::new(
                                field.span(),
                                "specta: named field must have an identifier",
                            )
                        })?;
                        push_field_ops(
                            &mut ops,
                            names,
                            field_info,
                            &field.ty,
                            Some(field_name),
                            used_generic_types,
                            bounded_params,
                            build,
                            has_lifetimes,
                        );
                    }
                }
            }
        }
    }

    push_resolved_container_ops(&mut ops, container_runtime_attrs);
    Ok(ops)
}
