use attr::*;
use r#enum::encode_enum_ops;
use proc_macro2::{Literal, TokenStream};
use quote::{ToTokens, format_ident, quote};
use r#struct::{
    ContainerItems, EncodedStruct, container_has_reference, decode_items, encode_struct,
};
use syn::{Data, DeriveInput, GenericParam, Token, parse2, punctuated::Punctuated};

use crate::derive::attr::parse::{invisible, parse_skip_default_generic, unraw_raw_ident};

use self::generics::{
    BuildKind, ResolvedTy, TypeScan, add_type_to_where_clause, all_type_param_idents,
    fallback_placeholder_ident, generics_with_ident_and_bounds_only, generics_with_ident_only,
    pack_placeholder_name, placeholder_tokens, resolve_ty_spec, shares_field_isolation,
    type_with_inferred_ref_lifetimes, used_type_params,
};
use self::serde::{ContainerRuntimeAttrs, Conversions};

pub(crate) mod attr;
mod r#enum;
mod field;
mod generics;
mod serde;
mod r#struct;

/// Field flag bit positions (mirrored in `specta/src/internal.rs`).
pub(crate) const FIELD_NULLABLE: u8 = 1 << 0;
pub(crate) const FIELD_OPTIONAL: u8 = 1 << 1;
pub(crate) const FIELD_INLINE: u8 = 1 << 2;
pub(crate) const FIELD_TYPE_OVERRIDE: u8 = 1 << 3;
pub(crate) const FIELD_SKIP: u8 = 1 << 4;
pub(crate) const FIELD_ISOLATE: u8 = 1 << 5;

/// Variant flag bit positions (mirrored in `specta/src/internal.rs`).
pub(crate) const VARIANT_SKIP: u8 = 1 << 0;
pub(crate) const VARIANT_TYPE_OVERRIDE: u8 = 1 << 1;

/// Generic metadata flag bit positions (mirrored in `specta/src/internal.rs`).
const GENERIC_HAS_CONST_PARAM: u8 = 1 << 0;
const GENERIC_INLINE: u8 = 1 << 1;
const GENERIC_ISOLATE_BODY: u8 = 1 << 2;

/// The generic context a container's runtime attributes are lowered in.
pub(crate) type GenericsContext<'a> = (&'a [&'a syn::Ident], &'a [&'a syn::Ident], BuildKind);

/// The paths the generated code uses.
pub(crate) struct Names {
    /// The real path of the `specta` crate.
    pub(crate) crate_ref: syn::Path,
    /// The aliased `Type` trait (`__T`).
    pub(crate) ty: syn::Ident,
    /// The aliased `__internal` module (`__S`).
    pub(crate) internal: syn::Ident,
    /// The aliased `__internal::Op` enum (`__O`).
    pub(crate) op: syn::Ident,
}

fn call_site_ident(name: &str) -> syn::Ident {
    syn::Ident::new(name, proc_macro2::Span::call_site())
}

impl Names {
    fn new(crate_ref: syn::Path) -> Self {
        Self {
            crate_ref,
            ty: call_site_ident("__T"),
            internal: call_site_ident("__S"),
            op: call_site_ident("__O"),
        }
    }

    fn imports(&self, needs_ty: bool, needs_op: bool) -> TokenStream {
        let crate_ref = &self.crate_ref;
        match (needs_ty, needs_op) {
            (false, false) => quote!(use #crate_ref::__internal as __S;),
            (true, false) => quote!(use #crate_ref::{Type as __T, __internal as __S};),
            (false, true) => quote!(use #crate_ref::__internal::{self as __S, Op as __O};),
            (true, true) => {
                quote!(use #crate_ref::{Type as __T, __internal::{self as __S, Op as __O}};)
            }
        }
    }
}

/// The derive's entry point.
pub(crate) fn expand(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    expand_tokens(input.into())
        .unwrap_or_else(|err| err.into_compile_error())
        .into()
}

/// Lowers one `#[derive(Type)]` input to the tokens it expands to.
fn expand_tokens(input: TokenStream) -> syn::Result<TokenStream> {
    let parsed = parse2::<DeriveInput>(input)?;
    let DeriveInput {
        ident: raw_ident,
        generics,
        data,
        attrs,
        ..
    } = &parsed;

    let allow_deprecated = allows_deprecated(&parsed).then(|| quote!(#[allow(deprecated)]));
    let container_attrs = ContainerAttr::from_syn_attrs(attrs)?;

    if container_attrs.r#type.is_some() && container_attrs.transparent {
        return Err(syn::Error::new(
            raw_ident.span(),
            "specta: `#[specta(type = ...)]` cannot be combined with `#[specta(transparent)]`",
        ));
    }

    if let Data::Union(data) = data {
        return Err(syn::Error::new_spanned(
            data.union_token,
            "specta: Union types are not supported by Specta yet!",
        ));
    }

    let names = Names::new(
        container_attrs
            .crate_name
            .clone()
            .unwrap_or_else(|| syn::Path::from(call_site_ident("specta"))),
    );
    let crate_ref = &names.crate_ref;
    let s = &names.internal;
    let o = &names.op;
    let ty_trait = &names.ty;

    let ident = container_attrs
        .remote
        .clone()
        .unwrap_or_else(|| raw_ident.to_token_stream());
    let name = unraw_raw_ident(raw_ident);

    let items = decode_items(&names, &container_attrs, data)?;

    let has_lifetimes = generics.lifetimes().next().is_some();
    let has_type_param = generics
        .params
        .iter()
        .any(|param| matches!(param, GenericParam::Type(_)));
    let has_const_param = generics
        .params
        .iter()
        .any(|param| matches!(param, GenericParam::Const(_)));

    let conversions: Vec<&syn::Type> = if has_type_param {
        container_attrs
            .serde
            .as_ref()
            .map(|s| s.conversions().collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let used_type_params = used_type_params(
        generics,
        data,
        container_attrs.r#type.as_ref(),
        &items,
        &conversions,
    )?;
    let used_generic_types = &used_type_params.idents;

    let bounded = bounded_params(
        generics,
        container_attrs.bound.as_deref(),
        used_generic_types,
    );

    let container_names_param = if container_attrs.r#type.is_none()
        && !used_generic_types.is_empty()
        && container_attrs
            .serde
            .as_ref()
            .is_some_and(serde::ContainerAttrs::has_conversions)
    {
        let all_params = all_type_param_idents(generics);
        conversions
            .iter()
            .any(|ty| !TypeScan::of(ty, &all_params).mentions_nothing())
    } else {
        false
    };

    let erase_generics = container_attrs.bound.as_ref().is_some_and(Vec::is_empty);

    let uses_define_named =
        (!has_type_param || erase_generics) && !has_const_param && !container_attrs.inline;

    let needs_declaration = !used_generic_types.is_empty() && !erase_generics;

    let declaration_from_placeholders = needs_declaration
        && !used_type_params.opaque
        && container_attrs.bound.is_none()
        && generics.where_clause.is_none()
        && !has_const_param
        && !container_names_param
        && generics
            .params
            .iter()
            .all(|param| !matches!(param, GenericParam::Type(param) if !param.bounds.is_empty()));

    let decl_attrs: Vec<TokenStream> = if container_attrs.r#type.is_some() {
        let mut entries = vec![quote!(#o::AB("specta:type_override"))];
        if let Some(serde_attrs) = &container_attrs.serde {
            let lowered =
                serde::container_attr_entries(&names, serde_attrs, Conversions::SourceOnly);
            entries.extend(lowered.static_ops);
        }
        entries
    } else if container_attrs.transparent
        && !container_attrs.serde_transparent()
        && !matches!(data, Data::Struct(data) if matches!(&data.fields, syn::Fields::Unnamed(fields) if fields.unnamed.len() == 1))
    {
        vec![quote!(#o::AB("specta:type_override"))]
    } else {
        Vec::new()
    };

    let lower_container_attrs = |build: BuildKind| -> ContainerRuntimeAttrs {
        if container_attrs.r#type.is_some() {
            return ContainerRuntimeAttrs::default();
        }
        let Some(serde_attrs) = &container_attrs.serde else {
            return ContainerRuntimeAttrs::default();
        };
        let generics_ctx = (!used_generic_types.is_empty()).then_some((
            used_generic_types.as_slice(),
            bounded.as_slice(),
            build,
        ));
        serde::container_attr_entries(&names, serde_attrs, Conversions::Resolve(generics_ctx))
    };

    let concrete_container_attrs = lower_container_attrs(BuildKind::Concrete);

    let docs = &container_attrs.common.doc;
    let has_meta = container_attrs.identity.is_some()
        || container_attrs.common.deprecated.is_some()
        || !decl_attrs.is_empty();

    let encode_generic_body = |build: BuildKind,
                               container_runtime_attrs: &ContainerRuntimeAttrs|
     -> syn::Result<(TokenStream, bool)> {
        if let Some(container_ty) = &container_attrs.r#type {
            let container_ty = type_with_inferred_ref_lifetimes(container_ty);
            let op =
                match resolve_ty_spec(&names, &container_ty, used_generic_types, &bounded, build) {
                    ResolvedTy::Plain { ty, isolate } => {
                        let flag = Literal::u8_unsuffixed(if isolate { FIELD_ISOLATE } else { 0 });
                        quote!(#o::O(<#ty as #ty_trait>::definition, #flag))
                    }
                    ResolvedTy::DeclRoot { decl_ty, slots } => {
                        quote!(#o::OD(
                            ::std::any::type_name::<#decl_ty>,
                            <#decl_ty as #ty_trait>::definition,
                            &[#(#slots),*],
                        ))
                    }
                };
            return Ok((invisible(quote!(#s::Body::Ops(&[#op]))), true));
        }

        match (data, &items) {
            (Data::Struct(data), ContainerItems::Struct(items)) => {
                let encoded = encode_struct(
                    &names,
                    &container_attrs,
                    container_runtime_attrs,
                    data,
                    items,
                    used_generic_types,
                    &bounded,
                    build,
                    has_lifetimes,
                    false,
                )?;
                let uses_op = encoded.uses_op();
                Ok((invisible(encoded.into_generic_body(&names)), uses_op))
            }
            (Data::Enum(data), ContainerItems::Enum(items)) => {
                let ops = encode_enum_ops(
                    &names,
                    &container_attrs,
                    container_runtime_attrs,
                    data,
                    items,
                    used_generic_types,
                    &bounded,
                    build,
                    has_lifetimes,
                )?;
                Ok((invisible(quote!(#s::Body::Ops(&[#(#ops),*]))), true))
            }
            _ => unreachable!(),
        }
    };

    let (body_tokens, imports) = if uses_define_named {
        let plain_fast_path = if !has_meta
            && container_attrs.r#type.is_none()
            && let (Data::Struct(data), ContainerItems::Struct(items)) = (data, &items)
        {
            Some(encode_struct(
                &names,
                &container_attrs,
                &concrete_container_attrs,
                data,
                items,
                used_generic_types,
                &bounded,
                BuildKind::Concrete,
                has_lifetimes,
                false,
            )?)
        } else {
            None
        };

        match plain_fast_path {
            Some(EncodedStruct::UnitPlain) => (
                quote! {
                    static _M: #s::Id = #s::Id::new(module_path!(), #name);
                    types.__define_unit_plain(&_M, #docs)
                },
                names.imports(false, false),
            ),
            Some(EncodedStruct::NamedPlain(slice)) => {
                let slice = invisible(slice);
                (
                    quote! {
                        static _M: #s::Id = #s::Id::new(module_path!(), #name);
                        types.__define_named_plain(&_M, #docs, #slice)
                    },
                    names.imports(true, false),
                )
            }
            Some(EncodedStruct::UnnamedPlain(slice)) => {
                let slice = invisible(slice);
                (
                    quote! {
                        static _M: #s::Id = #s::Id::new(module_path!(), #name);
                        types.__define_unnamed_plain(&_M, #docs, #slice)
                    },
                    names.imports(true, false),
                )
            }
            other => {
                let mut ops = Vec::new();
                if let Some(identity) = &container_attrs.identity {
                    let id_key = &identity.key;
                    let version = identity.version;
                    ops.push(quote!(#o::Key(#id_key, #version)));
                }
                if let Some(dep) =
                    deprecated_op_tokens(o, container_attrs.common.deprecated.as_ref())
                {
                    ops.push(dep);
                }
                ops.extend(decl_attrs);

                let needs_ty = if let Some(container_ty) = &container_attrs.r#type {
                    let container_ty = type_with_inferred_ref_lifetimes(container_ty);
                    match resolve_ty_spec(
                        &names,
                        &container_ty,
                        used_generic_types,
                        &bounded,
                        BuildKind::Concrete,
                    ) {
                        ResolvedTy::Plain { ty, isolate } => {
                            let flag =
                                Literal::u8_unsuffixed(if isolate { FIELD_ISOLATE } else { 0 });
                            ops.push(quote!(#o::O(<#ty as #ty_trait>::definition, #flag)));
                        }
                        ResolvedTy::DeclRoot { decl_ty, slots } => {
                            ops.push(quote!(#o::OD(
                                ::std::any::type_name::<#decl_ty>,
                                <#decl_ty as #ty_trait>::definition,
                                &[#(#slots),*],
                            )));
                        }
                    }
                    true
                } else if let Some(EncodedStruct::Ops(struct_ops)) = other {
                    ops.extend(struct_ops);
                    true
                } else {
                    match (data, &items) {
                        (Data::Struct(data), ContainerItems::Struct(items)) => {
                            let EncodedStruct::Ops(struct_ops) = encode_struct(
                                &names,
                                &container_attrs,
                                &concrete_container_attrs,
                                data,
                                items,
                                used_generic_types,
                                &bounded,
                                BuildKind::Concrete,
                                has_lifetimes,
                                true,
                            )?
                            else {
                                unreachable!("force_ops always produces EncodedStruct::Ops");
                            };
                            ops.extend(struct_ops);
                            !matches!(data.fields, syn::Fields::Unit)
                                || !concrete_container_attrs.resolved_ops.is_empty()
                        }
                        (Data::Enum(data), ContainerItems::Enum(items)) => {
                            ops.extend(encode_enum_ops(
                                &names,
                                &container_attrs,
                                &concrete_container_attrs,
                                data,
                                items,
                                used_generic_types,
                                &bounded,
                                BuildKind::Concrete,
                                has_lifetimes,
                            )?);
                            true
                        }
                        _ => unreachable!(),
                    }
                };

                let ops_slice = invisible(quote!(&[#(#ops),*]));
                (
                    quote! {
                        static _M: #s::Id = #s::Id::new(module_path!(), #name);
                        types.__define_ops(&_M, #docs, #ops_slice)
                    },
                    names.imports(needs_ty, true),
                )
            }
        }
    } else {
        let placeholder_params: Vec<&syn::Ident> = used_generic_types
            .iter()
            .filter(|ident| !bounded.contains(*ident))
            .copied()
            .collect();
        let build_placeholders = fallback_placeholder_definitions(&names, &placeholder_params);

        let has_generic_default = !erase_generics
            && generics
                .params
                .iter()
                .any(|param| matches!(param, GenericParam::Type(ty) if ty.default.is_some()));

        let mut static_generics: Vec<TokenStream> = Vec::new();
        let mut default_generics: Vec<TokenStream> = Vec::new();
        let mut instantiation_params: Vec<TokenStream> = Vec::new();

        if !erase_generics {
            let all_params = has_generic_default.then(|| all_type_param_idents(generics));

            for param in &generics.params {
                let GenericParam::Type(t) = param else {
                    continue;
                };

                let i = &t.ident;
                let used = used_generic_types.contains(&i);
                let skip_default = if t.attrs.is_empty() {
                    false
                } else {
                    parse_skip_default_generic(&t.attrs)?
                };

                if !used {
                    instantiation_params.push(quote!(#s::P::S));
                    if skip_default {
                        let i_str = i.to_string();
                        if has_generic_default {
                            default_generics.push(quote!(#s::GD::P(#i_str)));
                        } else {
                            static_generics.push(quote!(#s::gd(#i_str)));
                        }
                    }
                    continue;
                }

                let i_str = i.to_string();
                instantiation_params.push(quote!(#s::P::R(
                    #i_str,
                    ::std::any::type_name::<#i>,
                    <#i as #ty_trait>::definition,
                )));

                if has_generic_default {
                    let gd_entry = match (&t.default, skip_default) {
                        (_, true) | (None, false) => quote!(#s::GD::P(#i_str)),
                        (Some(default), false) => {
                            let erased_default =
                                TypeScan::of(default, all_params.as_deref().unwrap_or(&[]))
                                    .mentioned()
                                    .iter()
                                    .any(|param| !used_generic_types.contains(param));

                            if erased_default {
                                quote!(#s::GD::P(#i_str))
                            } else {
                                let default = type_with_inferred_ref_lifetimes(default);
                                match resolve_ty_spec(
                                    &names,
                                    &default,
                                    used_generic_types,
                                    &bounded,
                                    BuildKind::Declaration,
                                ) {
                                    ResolvedTy::Plain { ty, isolate } => {
                                        let flag = Literal::u8_unsuffixed(if isolate {
                                            FIELD_ISOLATE
                                        } else {
                                            0
                                        });
                                        quote!(#s::GD::D(#i_str, <#ty as #ty_trait>::definition, #flag))
                                    }
                                    ResolvedTy::DeclRoot { decl_ty, slots } => {
                                        quote!(#s::GD::DR(
                                            #i_str,
                                            ::std::any::type_name::<#decl_ty>,
                                            <#decl_ty as #ty_trait>::definition,
                                            &[#(#slots),*],
                                        ))
                                    }
                                }
                            }
                        }
                    };
                    default_generics.push(gd_entry);
                } else {
                    static_generics.push(quote!(#s::gd(#i_str)));
                }
            }
        }

        let mut gflags: u8 = 0;
        if has_const_param {
            gflags |= GENERIC_HAS_CONST_PARAM;
        }
        if container_attrs.inline {
            gflags |= GENERIC_INLINE;
        }
        if shares_field_isolation(used_generic_types) {
            gflags |= GENERIC_ISOLATE_BODY;
        }
        let gflags_lit = Literal::u8_unsuffixed(gflags);

        let use_body_struct = declaration_from_placeholders
            && !has_lifetimes
            && !container_has_reference(&container_attrs, data, &items);

        let mut uses_op = !decl_attrs.is_empty();
        let (body_item, concrete_ref, decl_ref) = if use_body_struct {
            let (concrete_body, body_uses_op) =
                encode_generic_body(BuildKind::Concrete, &concrete_container_attrs)?;
            uses_op |= body_uses_op;
            let params = used_generic_types;
            let placeholders = placeholder_params
                .iter()
                .enumerate()
                .map(|(index, ident)| placeholder_tokens(s, ident, index));
            let body_struct = quote! {
                struct __B<#(#params),*>(::core::marker::PhantomData<fn() -> (#(#params,)*)>);
                impl<#(#params: #ty_trait),*> __B<#(#params),*> {
                    const V: #s::Body<'static> = #concrete_body;
                }
            };
            (
                Some(invisible(body_struct)),
                quote!(&__B::<#(#params),*>::V),
                quote!(&__B::<#(#placeholders),*>::V),
            )
        } else if !needs_declaration {
            let (concrete_body, body_uses_op) =
                encode_generic_body(BuildKind::Concrete, &concrete_container_attrs)?;
            uses_op |= body_uses_op;
            (
                Some(quote!(let __body = #concrete_body;)),
                quote!(&__body),
                quote!(&__body),
            )
        } else {
            let (concrete_body, c_uses_op) =
                encode_generic_body(BuildKind::Concrete, &concrete_container_attrs)?;
            let decl_container_attrs = if container_names_param {
                lower_container_attrs(BuildKind::Declaration)
            } else {
                concrete_container_attrs
            };
            let (decl_body, d_uses_op) =
                encode_generic_body(BuildKind::Declaration, &decl_container_attrs)?;
            uses_op |= c_uses_op | d_uses_op;
            (None, quote!(&#concrete_body), quote!(&#decl_body))
        };

        let key = match &container_attrs.identity {
            Some(identity) => {
                let key = &identity.key;
                let version = identity.version;
                quote!(Some((#key, #version)))
            }
            None => quote!(None),
        };
        let dep = deprecated_spec_tokens(container_attrs.common.deprecated.as_ref());

        let meta_static = quote! {
            static _M: #s::GM<'static> = #s::GM(
                #s::Id::new(module_path!(), #name),
                #key,
                #docs,
                #dep,
                &[#(#decl_attrs),*],
                &[#(#static_generics),*],
                #gflags_lit,
            );
        };

        let call = if has_generic_default {
            quote! {
                types.__define_generic_defaults(
                    &_M,
                    &[#(#default_generics),*],
                    &[#(#instantiation_params),*],
                    #concrete_ref,
                    #decl_ref,
                )
            }
        } else {
            quote! {
                types.__define_generic(
                    &_M,
                    &[#(#instantiation_params),*],
                    #concrete_ref,
                    #decl_ref,
                )
            }
        };

        (
            invisible(quote! {
                #build_placeholders
                #body_item
                #meta_static
                #call
            }),
            names.imports(true, uses_op),
        )
    };

    let bounds = generics_with_ident_and_bounds_only(generics);
    let type_args = generics_with_ident_only(generics);
    let where_bound = add_type_to_where_clause(
        crate_ref,
        generics,
        container_attrs.bound.as_deref(),
        used_generic_types,
    );

    let has_generic_params = has_type_param || has_const_param;
    let collect = (cfg!(feature = "DO_NOT_USE_collect")
        && !has_generic_params
        && !container_attrs.inline
        && container_attrs.collect.unwrap_or(true))
    .then(|| {
        let export_fn_name = format_ident!("__push_specta_type_{}", raw_ident);

        let generic_params = generics
            .params
            .iter()
            .filter(|param| matches!(param, syn::GenericParam::Type(_)))
            .map(|_| quote! { () });

        quote! {
            #[doc(hidden)]
            #[allow(non_snake_case)]
            #allow_deprecated
            #[#crate_ref::collect::internal::small_ctor::ctor]
            unsafe fn #export_fn_name() {
                #crate_ref::collect::internal::register::<#ident<#(#generic_params),*>>();
            }
        }
    });

    Ok(quote! {
        #[automatically_derived]
        #allow_deprecated
        impl #bounds #crate_ref::Type for #ident #type_args #where_bound {
            fn definition(types: &mut #crate_ref::Types) -> #crate_ref::datatype::DataType {
                #imports
                #body_tokens
            }
        }

        #collect
    })
}

fn attr_allows_deprecated(attr: &syn::Attribute) -> bool {
    let path = attr.path();
    path.is_ident("deprecated")
        || (path.is_ident("allow") || path.is_ident("expect"))
            && attr
                .parse_args_with(Punctuated::<syn::Meta, Token![,]>::parse_terminated)
                .is_ok_and(|lints| lints.iter().any(|lint| lint.path().is_ident("deprecated")))
}

fn allows_deprecated(input: &DeriveInput) -> bool {
    if input.attrs.iter().any(attr_allows_deprecated) {
        return true;
    }

    match &input.data {
        Data::Struct(data) => data
            .fields
            .iter()
            .any(|field| field.attrs.iter().any(attr_allows_deprecated)),
        Data::Enum(data) => data.variants.iter().any(|variant| {
            variant.attrs.iter().any(attr_allows_deprecated)
                || variant
                    .fields
                    .iter()
                    .any(|field| field.attrs.iter().any(attr_allows_deprecated))
        }),
        Data::Union(data) => data
            .fields
            .named
            .iter()
            .any(|field| field.attrs.iter().any(attr_allows_deprecated)),
    }
}

/// Emits local fallback placeholder structs only for generic parameters whose
/// UTF-8 name exceeds 16 bytes (all shorter names reuse `specta::__internal::PH<N>`).
fn fallback_placeholder_definitions(names: &Names, params: &[&syn::Ident]) -> TokenStream {
    let crate_ref = &names.crate_ref;
    let ty = &names.ty;
    let s = &names.internal;

    let mut out = TokenStream::new();
    for (index, ident) in params.iter().enumerate() {
        let name = ident.to_string();
        if pack_placeholder_name(&name).is_some() {
            continue;
        }
        let placeholder = fallback_placeholder_ident(index);
        out.extend(quote! {
            struct #placeholder;
            impl #ty for #placeholder {
                fn definition(_: &mut #crate_ref::Types) -> #crate_ref::datatype::DataType {
                    #s::generic(#name)
                }
            }
        });
    }
    out
}

fn predicates_bound_param<'a>(
    predicates: impl Iterator<Item = &'a syn::WherePredicate>,
    ident: &syn::Ident,
) -> bool {
    predicates.into_iter().any(|predicate| {
        matches!(
            predicate,
            syn::WherePredicate::Type(predicate)
                if !predicate.bounds.is_empty()
                    && matches!(
                        &predicate.bounded_ty,
                        syn::Type::Path(bounded)
                            if bounded.qself.is_none()
                                && bounded.path.segments.len() == 1
                                && &bounded.path.segments[0].ident == ident
                    )
        )
    })
}

fn bounded_params<'a>(
    generics: &'a syn::Generics,
    custom_bounds: Option<&[syn::WherePredicate]>,
    used_generic_types: &[&'a syn::Ident],
) -> Vec<&'a syn::Ident> {
    used_generic_types
        .iter()
        .copied()
        .filter(|ident| {
            let inline = matches!(
                generics.params.iter().find(
                    |param| matches!(param, GenericParam::Type(param) if param.ident == **ident)
                ),
                Some(GenericParam::Type(param)) if !param.bounds.is_empty()
            );

            let where_clause = generics.where_clause.as_ref().is_some_and(|where_clause| {
                predicates_bound_param(where_clause.predicates.iter(), ident)
            });

            let custom = custom_bounds
                .is_some_and(|predicates| predicates_bound_param(predicates.iter(), ident));

            inline || where_clause || custom
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    #[test]
    fn container_skip_attr_filters_before_parsing() {
        let input = quote! {
            #[specta(skip_attr = "custom")]
            #[custom(flag = %value)]
            struct Skipped {
                a: String,
            }
        };

        expand_tokens(input).expect("a skipped container attribute should not be parsed");
    }

    #[test]
    fn remote_rejects_generic_arguments() {
        let input = quote! {
            #[specta(remote = some::Remote<T>)]
            struct Local<T> {
                a: T,
            }
        };

        let err = expand_tokens(input).expect_err("remote arguments should be rejected");
        assert!(
            err.to_string().contains("without generic arguments"),
            "{err}"
        );
    }
}
