use attr::*;
use r#enum::parse_enum;
use proc_macro2::TokenStream;
use quote::{ToTokens, format_ident, quote};
use r#struct::{ContainerItems, decode_items, parse_struct};
use syn::{Data, DeriveInput, GenericParam, Token, parse2, punctuated::Punctuated};

use crate::derive::attr::parse::{AttrExtract, invisible, parse_attrs, unraw_raw_ident};

use self::generics::{
    BuildKind, TypeScan, add_type_to_where_clause, all_type_param_idents, build_generics,
    build_lifetime_params, build_where_clause, generics_with_ident_and_bounds_only,
    generics_with_ident_only, placeholder_ident, resolve_ty_expr, retain_build_lifetime_predicates,
    shares_field_isolation, type_with_inferred_lifetimes, used_type_params,
};
use self::serde::AttributeTarget;

pub(crate) mod attr;
mod r#enum;
mod field;
mod generics;
mod serde;
mod r#struct;

/// The generic context a container's runtime attributes are lowered in.
///
/// A `serde(from)`/`try_from`/`into` conversion type may mention the container's
/// type parameters, so it is resolved exactly like a field type: through the
/// declaration/concrete substitution of the build it lands in.
pub(crate) type GenericsContext<'a> = (
    &'a Names,
    &'a [&'a syn::Ident],
    &'a [&'a syn::Ident],
    BuildKind,
);

/// The paths the generated code uses.
///
/// Almost all of a derive's output lands in the body of `fn definition`, which
/// refers to `Type`, `Types` and the `datatype` module several thousand times
/// across a crate. That body therefore imports them under three short aliases
/// and uses those everywhere, instead of repeating `<crate>::` and the module
/// path at every reference.
///
/// The aliases live in `fn definition`'s body only. The `impl` header (and its
/// `where` clause), `build`'s predicates and the collected registration keep
/// [`Names::crate_ref`], so a compiler message a user sees never names one of
/// them.
pub(crate) struct Names {
    /// The real path of the `specta` crate.
    pub(crate) crate_ref: syn::Path,
    /// The aliased `Type` trait. All three aliases are single-segment paths, so
    /// they are idents: `parse_quote!` would lex and re-parse a token stream per
    /// name, which is an order of magnitude more work than `Ident::new`.
    ty: syn::Ident,
    /// The aliased `Types` collection.
    types: syn::Ident,
    /// The aliased `datatype` module, used as `#dt::Field`.
    dt: syn::Ident,
}

/// A single-segment path or identifier rooted at the call site.
fn call_site_ident(name: &str) -> syn::Ident {
    syn::Ident::new(name, proc_macro2::Span::call_site())
}

impl Names {
    fn new(crate_ref: syn::Path) -> Self {
        Self {
            crate_ref,
            ty: call_site_ident("__T"),
            types: call_site_ident("__Types"),
            dt: call_site_ident("__D"),
        }
    }

    /// The aliases `fn definition`'s body imports.
    fn imports(&self) -> TokenStream {
        let crate_ref = &self.crate_ref;
        quote!(use #crate_ref::{Type as __T, Types as __Types, datatype as __D};)
    }
}

/// The attributes to lower, with the ones `#[specta(..)]` owns removed.
fn retained_attrs<'a>(
    raw_attrs: &'a [syn::Attribute],
    skip_attrs: &'a [String],
) -> impl Iterator<Item = &'a syn::Attribute> {
    raw_attrs.iter().filter(move |attr| {
        !attr
            .path()
            .segments
            .last()
            .is_some_and(|segment| skip_attrs.iter().any(|skip| segment.ident == skip.as_str()))
    })
}

/// Lower the Serde attributes of a container, variant or field into the inert `serde:*` runtime
/// attributes.
///
/// `target` is where the attributes are written: a place expression such as `e.attributes` for a
/// container or variant that is mutated in place, or [`AttributeTarget::Chain`] for a field, whose
/// whole value is one expression.
///
/// This is deliberately unconditional. The parsed attributes are just strings and the derive
/// never interprets them, so gating this behind a Cargo feature only made the recorded metadata
/// depend on graph-wide feature unification: a consumer of `specta` + `derive` + an exporter that
/// never depended on `specta-serde` silently lost every `rename`/`rename_all`/`untagged`
/// attribute. Interpretation stays in `specta-serde`. See
/// https://github.com/specta-rs/specta/issues/590.
pub(crate) fn build_runtime_attributes(
    names: &Names,
    scope: Scope,
    target: AttributeTarget,
    raw_attrs: &[syn::Attribute],
    skip_attrs: &[String],
    generics: Option<GenericsContext<'_>>,
) -> syn::Result<Option<TokenStream>> {
    let raw_attrs = retained_attrs(raw_attrs, skip_attrs);
    serde::lower_runtime_attributes(&names.ty, scope, target, raw_attrs, generics)
}

fn generic_type_and_const_args(
    generics: &syn::Generics,
    type_arg: impl Fn(&syn::TypeParam) -> TokenStream,
) -> Option<TokenStream> {
    generics
        .params
        .iter()
        .any(|param| matches!(param, GenericParam::Type(_) | GenericParam::Const(_)))
        .then(|| {
            let args = generics.params.iter().filter_map(|param| match param {
                GenericParam::Lifetime(_) => None,
                GenericParam::Const(param) => Some(param.ident.to_token_stream()),
                GenericParam::Type(param) => Some(type_arg(param)),
            });

            quote!(::<#(#args),*>)
        })
}

/// The derive's entry point.
pub(crate) fn expand(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    expand_tokens(input.into())
        .unwrap_or_else(|err| err.into_compile_error())
        .into()
}

/// Lowers one `#[derive(Type)]` input to the tokens it expands to.
///
/// Split from [`expand`] so the expansion works on `proc_macro2` tokens, which
/// the `proc_macro` entry point only converts at its boundary.
fn expand_tokens(input: TokenStream) -> syn::Result<TokenStream> {
    let parsed = parse2::<DeriveInput>(input)?;
    let DeriveInput {
        ident: raw_ident,
        generics,
        data,
        attrs,
        ..
    } = &parsed;

    // We pass all the attributes at the start and when decoding them pop them off the list.
    // This means at the end we can check for any that weren't consumed and throw an error.
    let raw_attrs = attrs; // Preserve raw attrs before parse_attrs shadows the variable
    let allow_deprecated = allows_deprecated(&parsed).then(|| quote!(#[allow(deprecated)]));
    let (attrs, container_attrs) = {
        // The skip list is a container attribute itself, but it has to be known
        // before the container attributes are decoded: a skipped attribute may
        // use syntax the shared metadata parser cannot represent.
        let skip_attrs = skip_attr_names(attrs)?;
        let mut attrs = parse_attrs_with_filter(attrs, &skip_attrs)?;
        let container_attrs = ContainerAttr::from_attrs(&mut attrs)?;
        (attrs, container_attrs)
    };

    let (crate_ref, names, ident, name) = {
        let crate_ref = container_attrs
            .crate_name
            .clone()
            .unwrap_or_else(|| syn::Path::from(call_site_ident("specta")));
        let names = Names::new(crate_ref.clone());

        if container_attrs.r#type.is_some() && container_attrs.transparent {
            return Err(syn::Error::new(
                raw_ident.span(),
                "specta: `#[specta(type = ...)]` cannot be combined with `#[specta(transparent)]`",
            ));
        }

        let ident = container_attrs
            .remote
            .clone()
            .unwrap_or_else(|| raw_ident.to_token_stream());

        let name = unraw_raw_ident(raw_ident);

        {
            reject_unknown_specta_attrs(&attrs, Scope::Container)?;
        }

        (crate_ref, names, ident, name)
    };
    // A declaration is identified by the `TypeId` of a marker declared inside
    // `fn definition`, unless it opts into a shared key. The marker is an item
    // in the function body, so a generic type has one marker for all of its
    // instantiations and each macro expansion has its own.
    //
    // The identity is passed as the leading `marker, label, key` arguments of
    // the registration entry points. `_SpectaMarker` is UpperCamelCase to rustc,
    // so the item only needs the `dead_code` allowance.
    let identity_item = quote! {
        #[allow(dead_code)]
        struct _SpectaMarker;
    };
    let key = match &container_attrs.identity {
        Some(identity) => {
            let key = &identity.key;
            let version = identity.version;
            quote!(Some((#key, #version)))
        }
        // The generated body already writes the prelude's `None`/`Some`
        // elsewhere, so the qualified spelling only made every registration
        // longer.
        None => quote!(None),
    };
    let identity = quote! {
        ::core::any::TypeId::of::<_SpectaMarker>(),
        concat!(module_path!(), "::", stringify!(#raw_ident)),
        #key
    };

    let dt = &names.dt;
    let types = &names.types;
    let ty_trait = &names.ty;
    let container_generics = generics;

    // Every item's attributes are decoded once here. The type-parameter scan and
    // both datatype builds read the same `FieldAttr`/`VariantAttr`, and for a
    // generic container that used to mean parsing every attribute three times.
    //
    // The scan runs before the container attributes are lowered: a serde
    // conversion type resolves through the same generic context a field type
    // does, so the context has to exist first.
    let items = { decode_items(&names, &container_attrs, data)? };

    let used_type_params = {
        // Parsed before the scan because a conversion type resolves through the
        // same generic context a field type does.
        let conversions =
            serde::conversion_types(retained_attrs(raw_attrs, &container_attrs.skip_attrs))?;
        used_type_params(
            generics,
            data,
            container_attrs.r#type.as_ref(),
            &items,
            &conversions,
        )?
    };
    let used_generic_types = &used_type_params.idents;

    let (bounded, has_const_param) = {
        let bounded = bounded_params(
            generics,
            container_attrs.bound.as_deref(),
            used_generic_types,
        );
        let has_const_param = generics
            .params
            .iter()
            .any(|param| matches!(param, GenericParam::Const(_)));
        (bounded, has_const_param)
    };

    // The bounds `build` carries, and the container lifetimes they name. The
    // build fns declare those lifetimes so a bound like `T: Trait<'a>` can be
    // kept; a field type's arguments keep the same lifetimes rather than
    // inferring them, which cannot satisfy their outlives relations.
    //
    // `build` resolves field types with the *concrete* generic arguments (so any
    // bounds a field's own type declaration requires are satisfied) and the
    // declaration then rewrites those arguments back to `Generic` placeholders.
    // It therefore needs the declared inline bounds on the parameter list plus
    // the container's `where` clause, the `#[specta(bound = "...")]` override
    // and the automatic `Type` predicates.
    let mut build_ty_where_bound = build_where_clause(
        &crate_ref,
        generics,
        container_attrs.bound.as_deref(),
        used_generic_types,
    );
    let build_lifetimes = build_ty_where_bound
        .as_ref()
        .map(|clause| build_lifetime_params(generics, &clause.predicates))
        .unwrap_or_default();
    if let Some(clause) = &mut build_ty_where_bound {
        retain_build_lifetime_predicates(clause, &build_lifetimes);
    }

    // Where the container-level runtime attributes are written. Without a
    // container type override the shape of the built datatype is known from the
    // input, so only the arm that can be reached is emitted.
    //
    // An enum binds its `Enum` value in the body `parse_enum` emits, so it can
    // write the attributes onto that value directly instead of converting to a
    // `DataType` and destructuring it again. Everything else builds the
    // datatype first and writes through it.
    //
    // Lowering is per build: a serde `from`/`try_from`/`into` conversion type may
    // name a type parameter and its recorded value is a `DataType`, so the
    // declaration build has to resolve the placeholder form while the concrete
    // build resolves the real argument. One shared block would bake whichever
    // resolution it was built with into both.
    let container_applies =
        |build: BuildKind| -> syn::Result<(Option<TokenStream>, Option<TokenStream>)> {
            let generics_ctx = (!used_generic_types.is_empty()).then_some((
                &names,
                used_generic_types.as_slice(),
                bounded.as_slice(),
                build,
            ));

            let mut enum_attrs_apply = None;
            let container_attrs_apply = if container_attrs.r#type.is_some() {
                // `#[specta(type = ...)]` replaces the container shape, so the
                // shape-level attributes have nothing to attach to. The
                // declaration keeps its name and rename; tagging, conversion and
                // field rules described the replaced shape.
                None
            } else if matches!(data, Data::Union(_)) {
                let struct_attrs = build_runtime_attributes(
                    &names,
                    Scope::Container,
                    AttributeTarget::Statements(quote!(s.attributes)),
                    raw_attrs,
                    &container_attrs.skip_attrs,
                    generics_ctx,
                )?;
                let enum_attrs = build_runtime_attributes(
                    &names,
                    Scope::Container,
                    AttributeTarget::Statements(quote!(en.attributes)),
                    raw_attrs,
                    &container_attrs.skip_attrs,
                    generics_ctx,
                )?;
                (struct_attrs.is_some() || enum_attrs.is_some()).then(|| {
                    quote! {
                        match &mut e {
                            #dt::DataType::Struct(s) => { #struct_attrs }
                            #dt::DataType::Enum(en) => { #enum_attrs }
                            _ => {}
                        }
                    }
                })
            } else if matches!(data, Data::Struct(_)) {
                build_runtime_attributes(
                    &names,
                    Scope::Container,
                    AttributeTarget::Statements(quote!(s.attributes)),
                    raw_attrs,
                    &container_attrs.skip_attrs,
                    generics_ctx,
                )?
                .map(|attrs| {
                    quote! {
                        if let #dt::DataType::Struct(s) = &mut e {
                            #attrs
                        }
                    }
                })
            } else {
                enum_attrs_apply = build_runtime_attributes(
                    &names,
                    Scope::Container,
                    AttributeTarget::Statements(quote!(e.attributes)),
                    raw_attrs,
                    &container_attrs.skip_attrs,
                    generics_ctx,
                )?;
                None
            };

            Ok((container_attrs_apply, enum_attrs_apply))
        };

    // Both builds lower the same attributes, and callers need the declaration's
    // copy for several decisions before the body is built. Lower each once.
    let concrete_container_attrs = container_applies(BuildKind::Concrete)?;
    let declaration_container_attrs = container_applies(BuildKind::Declaration)?;

    // `#[specta(type = ..)]` replaces the struct/enum node the container
    // attributes are normally written to, so they are written to the declaration
    // instead, with the same lowering. Which of them still apply to the replaced
    // shape is the format's decision, not the derive's. The declaration is also
    // marked as overridden, so a format can tell the body isn't the shape the
    // type's own (de)serialize impls use, even when there are no serde attributes.
    let type_override = "specta:type_override";
    let declaration_attributes = if container_attrs.r#type.is_some() {
        let serde_attrs = serde::lower_declaration_attributes(
            &names.ty,
            AttributeTarget::Statements(quote!(attributes)),
            retained_attrs(raw_attrs, &container_attrs.skip_attrs),
        )?;
        Some(quote! {
            attributes.insert(#type_override, true);
            #serde_attrs
        })
    } else if container_attrs.transparent
        && !serde::is_transparent(raw_attrs.iter())?
        && !matches!(data, Data::Struct(data) if matches!(&data.fields, syn::Fields::Unnamed(fields) if fields.unnamed.len() == 1))
    {
        // `#[specta(transparent)]` without serde's exports the one field as a
        // newtype, which isn't the struct serde reads unless it is one.
        Some(quote!(attributes.insert(#type_override, true);))
    } else {
        None
    };

    // Whether a container attribute resolves a user type naming one of the
    // parameters. Only a serde `from`/`try_from`/`into` conversion can: it
    // records the resolved type as a `DataType`, so a build at the placeholder
    // parameters would record the placeholder instead of the argument. Every
    // other attribute is a string or a flag, so both builds record the same
    // value and the declaration can be built from the concrete one.
    let container_names_param = {
        let names_param = |(container, enum_): &(Option<TokenStream>, Option<TokenStream>)| {
            container
                .as_ref()
                .is_some_and(|apply| names_type_param(apply, generics))
                || enum_
                    .as_ref()
                    .is_some_and(|apply| names_type_param(apply, generics))
        };

        names_param(&concrete_container_attrs) || names_param(&declaration_container_attrs)
    };

    // `#[specta(bound = "")]` erases the parameters from the exported
    // declaration: without the `Type` bound they cannot be resolved as arguments,
    // so the container is shaped like a non-generic one. Field types still
    // resolve as written, which is what lets a wrapper erase the parameter.
    let erase_generics = container_attrs.bound.as_ref().is_some_and(Vec::is_empty);

    // A container with no type parameters at all, no const parameter and no
    // container-wide inline request collapses to one `Types::define_named` call.
    // That call enters the empty substitution scope a non-generic container
    // needs by itself, so `build`'s body is not wrapped in a second copy of
    // itself (`Types::define_named`'s `build_ty`). Every other shape wraps.
    let uses_define_named = (!generics
        .params
        .iter()
        .any(|param| matches!(param, GenericParam::Type(_)))
        || erase_generics)
        && !has_const_param
        && !container_attrs.inline;

    // A container with used type parameters builds its datatype twice: the
    // canonical declaration (parameters replaced by placeholders) and a concrete
    // instantiation. Each half is emitted into its own nested function so only
    // the concrete one is monomorphised per instantiation.
    let needs_declaration = !used_generic_types.is_empty() && !erase_generics;

    // When the placeholders can stand in for every parameter, the declaration is
    // exactly the concrete build resolved at the placeholder types: a
    // placeholder's own definition *is* its `Generic`. That saves emitting the
    // declaration body a second time.
    //
    // This needs a parameter that no declared bound can make a field type
    // require (see `resolve_ty_expr`), no const parameter (`[T; N]` names it),
    // no opaque field type (it can't be rewritten to a placeholder) and no
    // container attribute resolving a user type (it would resolve it at the
    // placeholder instead of the concrete argument).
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

    // The body of one of the two builds, before the container-wide wrappers.
    // The result is wrapped in an invisible group: `wrap_body`, `build_fns` and
    // the final `quote!` each interpolate it again, and each interpolation would
    // otherwise clone every identifier in the datatype.
    let build_body = |build: BuildKind,
                      enum_attrs_apply: &Option<TokenStream>|
     -> syn::Result<(TokenStream, bool)> {
        let (body, uses_params) = if let Some(container_ty) = &container_attrs.r#type {
            let container_ty = type_with_inferred_lifetimes(container_ty, &build_lifetimes);
            let resolved =
                resolve_ty_expr(&names, &container_ty, used_generic_types, &bounded, build);
            let resolve = resolved.tokens;
            (
                quote!(#dt::inline(types, |types| #resolve)),
                resolved.uses_params,
            )
        } else {
            match (data, &items) {
                (Data::Struct(data), ContainerItems::Struct(items)) => parse_struct(
                    &names,
                    &container_attrs,
                    data,
                    items,
                    used_generic_types,
                    &bounded,
                    &build_lifetimes,
                    build,
                ),
                (Data::Enum(data), ContainerItems::Enum(items)) => parse_enum(
                    &names,
                    &container_attrs,
                    data,
                    items,
                    used_generic_types,
                    &bounded,
                    &build_lifetimes,
                    enum_attrs_apply.as_ref(),
                    build,
                ),
                (Data::Union(data), _) => Err(syn::Error::new_spanned(
                    data.union_token,
                    "specta: Union types are not supported by Specta yet!",
                )),
                // `decode_items` and `data` describe the same container, so no
                // other pairing can occur.
                _ => unreachable!(),
            }?
        };

        Ok((invisible(body), uses_params))
    };

    // The wrappers both builds share: the container runtime attributes, which
    // may replace a `#[specta(type = ...)]` shape, and — for a container with no
    // used type parameters — one empty substitution scope around the whole body.
    //
    // That single scope resolves every field concretely, so all of them are
    // isolated from the enclosing declaration scope (issue #609) without paying
    // for one scope per field. It covers the container attributes too, which
    // resolve their own `from`/`into` types. Covering the entire body is also
    // what makes the cursor bookkeeping in `definition` dead for such a
    // container: nothing `build` runs can consume a slot of the enclosing scope,
    // so the cursor it observes is the one it leaves behind.
    let wrap_body =
        |dt_expr: TokenStream, container_attrs_apply: &Option<TokenStream>| -> TokenStream {
            let dt_expr = if let Some(apply) = container_attrs_apply {
                quote! {{
                    let mut e = #dt_expr;
                    #apply
                    e
                }}
            } else {
                dt_expr
            };

            // Interpolated again below and by `build_fns`; the group makes those
            // copies free.
            let dt_expr = invisible(dt_expr);

            if shares_field_isolation(used_generic_types) && !uses_define_named {
                // The body is an expression, so the closure needs no block of its own.
                quote!(types.with_generic_substitution_fn(&[], |types| #dt_expr))
            } else {
                dt_expr
            }
        };

    let concrete_dt_expr = {
        let (dt_expr, _) = build_body(BuildKind::Concrete, &concrete_container_attrs.1)?;
        wrap_body(dt_expr, &concrete_container_attrs.0)
    };
    let (declaration_dt_expr, declaration_uses_params) =
        if needs_declaration && !declaration_from_placeholders {
            let (dt_expr, uses_params) =
                build_body(BuildKind::Declaration, &declaration_container_attrs.1)?;
            // The container's runtime attributes resolve their own `from`/`into`
            // types, which may name a parameter; the declaration build would
            // then name one too.
            let uses_params = uses_params || container_names_param;
            (
                Some(wrap_body(dt_expr, &declaration_container_attrs.0)),
                uses_params,
            )
        } else {
            (None, false)
        };

    let (bounds, type_args, where_bound, build_ty_bounds) = {
        let bounds = { generics_with_ident_and_bounds_only(generics) };
        let type_args = { generics_with_ident_only(generics) };
        let where_bound = add_type_to_where_clause(
            &crate_ref,
            generics,
            container_attrs.bound.as_deref(),
            used_generic_types,
        );
        let build_ty_bounds = {
            // Quoted once per build fn and interpolated again as an argument;
            // a group makes every use after the first a reference-count bump.
            build_generics(generics, build_ty_where_bound.as_ref()).map(invisible)
        };
        (bounds, type_args, where_bound, build_ty_bounds)
    };

    // `build_ty_where_bound` is quoted into both build fns; quote it once.
    let build_ty_where_bound = build_ty_where_bound
        .as_ref()
        .map(|clause| invisible(clause.to_token_stream()));

    // Everything from here on assembles the emitted scaffolding: the placeholder
    // types, the per-parameter declaration table, the build fns and the
    // `definition` body.
    let (definition, cow_import, collect, build_placeholders, build_fns) = {
        let placeholder_params = used_generic_types
            .iter()
            .filter(|ident| !bounded.contains(*ident))
            .copied()
            .collect::<Vec<_>>();
        let build_placeholders = { placeholder_definitions(&names, &placeholder_params) };

        // `build` keeps its parameter list even when the exported declaration
        // erases them: the field types still name them, so the call has to
        // instantiate the fn.
        let build_ty_passthrough_args =
            generic_type_and_const_args(generics, |ty| ty.ident.to_token_stream());

        // The declaration attributes are written by a `fn` item, which the
        // registration call takes as a `fn` pointer like the builds. Its values
        // never name a parameter, so it is compiled once per container.
        let (attributes_fn, attributes_arg) = match &declaration_attributes {
            None => (None, quote!(None)),
            Some(body) => (
                Some(quote! {
                    fn __attributes(_: &mut #types, attributes: &mut #dt::Attributes) {
                        #body
                    }
                }),
                quote!(Some(__attributes)),
            ),
        };

        // `generics_for_ndt` is the declaration's generic list;
        // `instantiation_params` is the per-parameter table
        // `Types::define_instantiation_params` resolves. A parameter the
        // implementation does not resolve is stepped over in place so the parameters
        // after it stay aligned (issue #609).
        let mut generics_for_ndt: Vec<TokenStream> = Vec::new();
        let mut instantiation_params: Vec<TokenStream> = Vec::new();

        for param in &generics.params {
            let GenericParam::Type(t) = param else {
                continue;
            };

            if erase_generics {
                continue;
            }

            let i = &t.ident;
            let used = used_generic_types.contains(&i);

            // Most parameters carry no attributes at all, so skip building the
            // parsed attribute list for them.
            let skip_default = if t.attrs.is_empty() {
                false
            } else {
                parse_attrs(&t.attrs)?
                    .extract("specta", "skip_default_generic")
                    .map(|attr| attr.parse_bool_or_true())
                    .transpose()?
                    .unwrap_or(false)
            };

            if !used {
                instantiation_params.push(invisible(quote!(
                    #crate_ref::InstantiationParam::Skipped
                )));

                if skip_default {
                    // Only this branch and the resolved one below name the
                    // parameter as a string; a parameter the implementation skips
                    // and does not declare never needs one.
                    let i_str = i.to_string();
                    generics_for_ndt.push(invisible(quote!(#dt::GenericDefinition::new(
                        Cow::Borrowed(#i_str),
                        None,
                    ))));
                }
                continue;
            }

            let i_str = i.to_string();

            let default = match (&t.default, skip_default) {
                (_, true) | (None, false) => quote!(None),
                (Some(default), false) => {
                    // The declaration omits parameters the type does not use, so a
                    // default that references one of them cannot be represented.
                    // Dropping the default avoids emitting a dangling name or
                    // requiring a `Type` bound for a parameter that is not
                    // exported; upstream's `generic_defaults_do_not_reference_
                    // erased_parameters` covers it.
                    let all_params = all_type_param_idents(generics);
                    let erased_default = TypeScan::of(default, &all_params)
                        .mentioned()
                        .iter()
                        .any(|param| !used_generic_types.contains(param));
                    if erased_default {
                        quote!(None)
                    } else {
                        // A default may reference another parameter (`U = T`), so
                        // resolve it with the same placeholder rewriting.
                        let resolved = resolve_ty_expr(
                            &names,
                            default,
                            used_generic_types,
                            &bounded,
                            BuildKind::Declaration,
                        );
                        let resolve = resolved.tokens;
                        quote!(Some(#resolve))
                    }
                }
            };

            generics_for_ndt.push(invisible(quote!(#dt::GenericDefinition::new(
                Cow::Borrowed(#i_str),
                #default,
            ))));
            instantiation_params.push(invisible(quote!(
                #crate_ref::InstantiationParam::Resolved {
                    name: #i_str,
                    identity: ::std::any::type_name::<#i>(),
                    definition: <#i as #ty_trait>::definition,
                }
            )));
        }

        // A declaration with generic parameters is not collected. The `()`
        // placeholders this used to register broke any parameter with a real
        // bound (`(): Display` does not hold), and a const parameter cannot be
        // guessed at all; the application registers the instantiations it
        // actually exports.
        let has_generic_params = generics
            .params
            .iter()
            .any(|param| !matches!(param, GenericParam::Lifetime(_)));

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

        let has_generic_default = generics
            .params
            .iter()
            .any(|param| matches!(param, GenericParam::Type(ty) if ty.default.is_some()));
        // `Cow` is named only by the generic-definition items, which use the const
        // `Cow::Borrowed` constructor because they are also built in a `static`.
        let cow_import = (!generics_for_ndt.is_empty()).then(|| {
            quote!(
                use std::borrow::Cow;
            )
        });
        // The generic instantiation path, which passes these declarations through a
        // `Types` entry point instead of assigning them in a closure.
        //
        // A parameter default can name another parameter (`U = T`), so its
        // declarations are resolved at runtime and cannot live in the `static` spec
        // the other instantiations use.
        let docs_arg = &container_attrs.common.doc;
        let instantiation_generic_identities = if erase_generics {
            Vec::new()
        } else {
            used_generic_types
                .iter()
                .map(|generic| invisible(quote!(std::any::type_name::<#generic>())))
                .collect()
        };

        // Which `definition` branch runs decides which of the deprecation forms
        // is needed — the owned one, the assignment statement or the promoted
        // `static` — so they are built in the branch that uses them. Building
        // both forms for every deprecated container was pure waste.
        let deprecated = container_attrs.common.deprecated.as_ref();
        let deprecated_arg = || {
            deprecated
                .map(|deprecated| deprecated_as_tokens(dt, deprecated))
                .unwrap_or_else(|| quote!(None))
        };
        // The entry points that take a borrow point at a `static`, so no
        // monomorphised `definition` needs a drop flag or a cleanup path for an
        // owned `Option<Deprecated>`. `Into::into` is not callable in a const
        // context, hence the separate const form.
        let (deprecated_static, deprecated_borrowed_arg) = match deprecated {
            Some(deprecated) => {
                let tokens = deprecated_as_const_tokens(dt, deprecated);
                (
                    invisible(quote!(static __SPECTA_DEPRECATED: #dt::Deprecated = #tokens;)),
                    invisible(quote!(Some(&__SPECTA_DEPRECATED))),
                )
            }
            None => (TokenStream::new(), quote!(None)),
        };

        // The nested functions that build the datatype. A container with used type
        // parameters gets one per half.
        //
        // `__declaration` only ever mentions placeholder types, so parameterising it
        // over them gives it exactly one monomorphisation per container — and none
        // at all for a container a crate never instantiates, which is what keeps a
        // crate that only *declares* generic types from paying for their declaration
        // bodies. When it resolves a bounded parameter through the substitution
        // scope (or names a const parameter) it carries the container's own generics
        // instead, and is instantiated per concrete argument.
        let (declaration_generics, declaration_args) = {
            if !needs_declaration {
                (None, None)
            } else if declaration_uses_params || has_const_param {
                (build_ty_bounds.clone(), build_ty_passthrough_args.clone())
            } else {
                let placeholders = placeholder_params
                    .iter()
                    .enumerate()
                    .map(|(index, _)| placeholder_ident(index))
                    .collect::<Vec<_>>();
                (
                    Some(invisible(quote!(<#(#placeholders: #ty_trait),*>))),
                    Some(invisible(quote!(::<#(#placeholders),*>))),
                )
            }
        };

        let build_fns = invisible({
            let builds = if needs_declaration {
                let declaration_fn = declaration_dt_expr.map(|declaration_dt_expr| {
                let declaration_where = if declaration_uses_params || has_const_param {
                    build_ty_where_bound.as_ref()
                } else {
                    None
                };

                quote! {
                    fn __declaration #declaration_generics (types: &mut #types) -> #dt::DataType #declaration_where {
                        #declaration_dt_expr
                    }
                }
            });

                quote! {
                    #declaration_fn

                    fn __concrete #build_ty_bounds (types: &mut #types) -> #dt::DataType #build_ty_where_bound {
                        #concrete_dt_expr
                    }
                }
            } else {
                quote! {
                    fn build #build_ty_bounds (types: &mut #types) -> #dt::DataType #build_ty_where_bound {
                        #concrete_dt_expr
                    }
                }
            };

            quote! {
                #builds
                #attributes_fn
            }
        });

        // Both builds are `fn` items, so they coerce to the `fn` pointers
        // `Types::define_instantiation_params` takes without a closure being
        // monomorphised per instantiation.
        let build_fn = invisible(quote!(build #build_ty_passthrough_args));
        let (build_ty_arg, build_reference_arg) = if needs_declaration {
            let concrete = invisible(quote!(__concrete #build_ty_passthrough_args));
            if declaration_from_placeholders {
                // The declaration *is* the concrete build at the placeholders. A
                // parameter the fields never mention resolves to nothing, so it can
                // take `()` and keep the instantiation shared.
                let args = container_generics
                    .params
                    .iter()
                    .filter_map(|param| match param {
                        GenericParam::Type(param) => Some(
                            placeholder_params
                                .iter()
                                .position(|used| **used == param.ident)
                                .map_or_else(
                                    || quote!(()),
                                    |index| placeholder_ident(index).to_token_stream(),
                                ),
                        ),
                        _ => None,
                    });
                (concrete, invisible(quote!(__concrete::<#(#args),*>)))
            } else {
                (concrete, invisible(quote!(__declaration #declaration_args)))
            }
        } else {
            (build_fn.clone(), build_fn.clone())
        };

        // A container that resolved no generic parameter leaves the substitution
        // bookkeeping in `definition` dead: nothing is resolved into the enclosing
        // scope and the cursor cannot move. Without a const parameter and without
        // inlining, that case also fixes every `init_with_sentinel` argument, so it
        // collapses to one `define_named` call; the branches below cover the two
        // remaining shapes.
        let definition = {
            if uses_define_named {
                let docs = &container_attrs.common.doc;
                let deprecated_arg = deprecated_arg();
                quote! {
                    types.define_named(
                        #identity,
                        #name,
                        module_path!(),
                        #docs,
                        #deprecated_arg,
                        #attributes_arg,
                        #build_ty_arg,
                    )
                }
            } else if instantiation_params.is_empty() {
                // A const parameter or `#[specta(inline)]` keeps the container off
                // `define_named`, but it declares no type parameters: an unused
                // parameter would have pushed a `Skipped` entry above, so the
                // generic list and the parameter table are both empty here. The
                // metadata builder, the parameter resolution and the inline
                // wrapping then live in `specta` instead of being assembled here.
                let inline = container_attrs.inline;
                quote! {
                    {
                        #deprecated_static

                        types.define_instantiation_params(
                            #identity,
                            #name,
                            module_path!(),
                            &[] as &[#dt::GenericDefinition],
                            #docs_arg,
                            #deprecated_borrowed_arg,
                            #attributes_arg,
                            &[],
                            &[],
                            #has_const_param,
                            #inline,
                            false,
                            #build_ty_arg,
                            #build_reference_arg,
                        )
                    }
                }
            } else {
                let inline = container_attrs.inline;
                let params = invisible(quote!(&[#(#instantiation_params),*]));
                let identities = invisible(quote!(&[#(#instantiation_generic_identities),*]));

                if has_generic_default {
                    // A generic default is resolved through `types`, so the
                    // `GenericDefinition` list is built at runtime and cannot be a
                    // `&'static` slice. Evaluate it into a binding first: passing it as
                    // an argument would borrow `types` while the call already holds it
                    // mutably. Deprecation metadata is owned here for the same reason.
                    let generics_value = invisible(quote!(
                        ::std::borrow::Cow::Owned(::std::vec::Vec::from([#(#generics_for_ndt),*]))
                    ));
                    let deprecated_arg = deprecated_arg();
                    quote! {
                        {
                            let __declaration_generics = #generics_value;

                            types.define_instantiation_params_owned(
                                #identity,
                                #name,
                                module_path!(),
                                __declaration_generics,
                                #docs_arg,
                                #deprecated_arg,
                                #attributes_arg,
                                #params,
                                #identities,
                                #has_const_param,
                                #inline,
                                false,
                                #build_ty_arg,
                                #build_reference_arg,
                            )
                        }
                    }
                } else {
                    // Everything that does not depend on the concrete arguments is a
                    // promoted constant or a shared `static`, and the metadata builder,
                    // the inline wrapping and the parameter resolution are compiled once
                    // in `specta`. The body is left with `type_name` plus one call: no
                    // `Cow` or `Option<Deprecated>` temporary, so no drop flag, drop
                    // glue or cleanup path either.
                    let generics = invisible(if generics_for_ndt.is_empty() {
                        quote!(&[] as &[#dt::GenericDefinition])
                    } else {
                        // A static, not a promoted constant: `GenericDefinition` needs
                        // drop, so `&[..]` inline would not be promoted.
                        quote!({
                            static __SPECTA_GENERICS: &[#dt::GenericDefinition] = &[#(#generics_for_ndt),*];
                            __SPECTA_GENERICS
                        })
                    });
                    quote! {
                        {
                            #deprecated_static

                            types.define_instantiation_params(
                                #identity,
                                #name,
                                module_path!(),
                                #generics,
                                #docs_arg,
                                #deprecated_borrowed_arg,
                                #attributes_arg,
                                #params,
                                #identities,
                                #has_const_param,
                                #inline,
                                false,
                                #build_ty_arg,
                                #build_reference_arg,
                            )
                        }
                    }
                }
            }
        };

        // Every non-`define_named` entry point above takes the inline flag and
        // enters the wrapper itself, so the definition is the expression as built.
        let definition = invisible(definition);

        (
            definition,
            cow_import,
            collect,
            build_placeholders,
            build_fns,
        )
    };

    let imports = invisible(names.imports());

    let emitted = {
        quote! {
            #[automatically_derived]
            #allow_deprecated
            impl #bounds #crate_ref::Type for #ident #type_args #where_bound {
                // The aliases are imported into the body, so this signature — which
                // is checked against the trait's — keeps the real paths.
                fn definition(types: &mut #crate_ref::Types) -> #crate_ref::datatype::DataType {
                    #cow_import
                    #imports

                    #identity_item
                    #build_placeholders

                    #build_fns

                    #definition
                }
            }

            #collect
        }
    };
    Ok(emitted)
}

/// Whether the derived items allow `deprecated`, which the user cannot do for
/// them. Like serde's derive, that is when the container, one of its variants
/// or one of its fields is `#[deprecated]` or allows `deprecated` (with
/// `allow` or `expect`), so a deprecated path the user names elsewhere (e.g.
/// `#[specta(type = ...)]`) still warns.
fn allows_deprecated(input: &DeriveInput) -> bool {
    fn fields(fields: &syn::Fields) -> impl Iterator<Item = &syn::Attribute> {
        fields.iter().flat_map(|field| &field.attrs)
    }
    let members: Vec<&syn::Attribute> = match &input.data {
        Data::Struct(data) => fields(&data.fields).collect(),
        Data::Enum(data) => data
            .variants
            .iter()
            .flat_map(|variant| variant.attrs.iter().chain(fields(&variant.fields)))
            .collect(),
        Data::Union(data) => data
            .fields
            .named
            .iter()
            .flat_map(|field| &field.attrs)
            .collect(),
    };

    input.attrs.iter().chain(members).any(|attr| {
        attr.path().is_ident("deprecated")
            || (attr.path().is_ident("allow") || attr.path().is_ident("expect"))
                && attr
                    .parse_args_with(Punctuated::<syn::Meta, Token![,]>::parse_terminated)
                    .is_ok_and(|lints| lints.iter().any(|lint| lint.path().is_ident("deprecated")))
    })
}

/// Declares a placeholder type for each of `params` that resolves to a
/// `Generic` node. The canonical declaration build substitutes these for the
/// corresponding parameters.
fn placeholder_definitions(names: &Names, params: &[&syn::Ident]) -> TokenStream {
    let ty = &names.ty;
    let types = &names.types;
    let dt = &names.dt;

    // A container with no generic parameter emits nothing: the empty `quote!`
    // and its group would be pure overhead on every non-generic derive.
    if params.is_empty() {
        return TokenStream::new();
    }

    let definitions = params.iter().enumerate().map(|(index, ident)| {
        let placeholder = placeholder_ident(index);
        let name = ident.to_string();

        invisible(quote! {
            struct #placeholder;
            impl #ty for #placeholder {
                fn definition(_: &mut #types) -> #dt::DataType {
                    #dt::Generic::new(#name.into()).into()
                }
            }
        })
    });

    quote!(#(#definitions)*)
}

/// Whether `tokens` name any type parameter of `generics`.
///
/// Field types are rewritten to placeholder types before they reach the
/// declaration build, so the only expression left that can still name a
/// parameter is the container's serde `from`/`into`/`try_from` conversion, which
/// resolves a user type verbatim. The answer only has to be conservative:
/// reporting a parameter makes the declaration build generic, which still
/// compiles.
fn names_type_param(tokens: &TokenStream, generics: &syn::Generics) -> bool {
    fn walk(tokens: TokenStream, params: &[&GenericParam]) -> bool {
        tokens.into_iter().any(|tree| match tree {
            proc_macro2::TokenTree::Ident(ident) => params.iter().any(|param| match param {
                GenericParam::Type(param) => param.ident == ident,
                GenericParam::Const(param) => param.ident == ident,
                GenericParam::Lifetime(_) => false,
            }),
            proc_macro2::TokenTree::Group(group) => walk(group.stream(), params),
            _ => false,
        })
    }

    walk(tokens.clone(), &generics.params.iter().collect::<Vec<_>>())
}

/// Whether any of the `predicates` bounds `ident`.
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

/// Generic parameters that declare at least one bound, inline, in the
/// container's `where` clause, or via `#[specta(bound = "...")]`.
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

    /// A skipped attribute is filtered before the full list is decoded, so its
    /// syntax only has to be valid for whatever registered it.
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

    /// The impl appends the input's parameters to the remote path, so a path
    /// with its own arguments used to emit `Remote<T><T>`.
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
