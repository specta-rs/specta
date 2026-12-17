use proc_macro2::{Literal, TokenStream};
use quote::quote;
use syn::{DataEnum, Fields, spanned::Spanned};

use super::{
    FIELD_ISOLATE, FIELD_SKIP, Names, VARIANT_SKIP, VARIANT_TYPE_OVERRIDE,
    attr::*,
    field::push_field_ops,
    generics::{BuildKind, ResolvedTy, resolve_ty_spec, type_with_inferred_ref_lifetimes},
    serde::ContainerRuntimeAttrs,
    r#struct::{VariantInfo, push_resolved_container_ops},
};

/// Encodes an enum into a flat sequence of `#o::*` bytecode ops starting with `#o::E`.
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
) -> syn::Result<Vec<TokenStream>> {
    if container_attrs.transparent {
        return Err(syn::Error::new(
            data.enum_token.span(),
            "#[specta(transparent)] is not allowed on an enum",
        ));
    }

    let s = &names.internal;
    let o = &names.op;
    let ty_trait = &names.ty;
    let mut ops = Vec::with_capacity(
        1 + variants.len() * 3
            + container_runtime_attrs.static_ops.len()
            + container_runtime_attrs.resolved_ops.len(),
    );

    ops.push(quote!(#o::E));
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
        let vflags_lit = Literal::u8_unsuffixed(vflags);

        let header = if attrs.r#type.is_some() {
            quote!(#o::VU(#name, #vflags_lit))
        } else {
            match &variant.fields {
                Fields::Unit => quote!(#o::V(#name, #vflags_lit)),
                Fields::Unnamed(_) => quote!(#o::VU(#name, #vflags_lit)),
                Fields::Named(_) => quote!(#o::VN(#name, #vflags_lit)),
            }
        };
        ops.push(header);

        if !attrs.common.doc.is_empty() {
            let docs = &attrs.common.doc;
            ops.push(quote!(#o::Doc(#docs)));
        }
        if let Some(dep) = deprecated_op_tokens(o, attrs.common.deprecated.as_ref()) {
            ops.push(dep);
        }
        ops.extend(info.runtime_attrs.iter().cloned());

        if attrs.skip {
            // A skipped variant is not exported, so resolving its override would add
            // an unnecessary `Type` bound to the container. It still keeps the Rust
            // field layout with untyped fields, because Serde may serialize that
            // payload even when Specta hides it, and specta-serde reads the layout to
            // recognise the wire shape.
            let skip_flag = Literal::u8_unsuffixed(FIELD_SKIP);
            match &variant.fields {
                Fields::Unit => {}
                Fields::Unnamed(_) => {
                    for _ in &info.fields {
                        ops.push(quote!(#o::U(#s::skip, #skip_flag)));
                    }
                }
                Fields::Named(_) => {
                    for f in &info.fields {
                        let fname = f.name.as_deref().unwrap_or("");
                        ops.push(quote!(#o::F(#fname, #s::skip, #skip_flag)));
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
                    let flag = Literal::u8_unsuffixed(if isolate { FIELD_ISOLATE } else { 0 });
                    ops.push(quote!(#o::U(<#ty as #ty_trait>::definition, #flag)));
                }
                ResolvedTy::DeclRoot { decl_ty, slots } => {
                    ops.push(quote!(#o::FD(
                        "",
                        ::std::any::type_name::<#decl_ty>,
                        <#decl_ty as #ty_trait>::definition,
                        0,
                        &[#(#slots),*],
                    )));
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

    push_resolved_container_ops(&mut ops, o, container_runtime_attrs);
    Ok(ops)
}
