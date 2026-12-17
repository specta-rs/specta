use attr::*;
use bytecode::{Encoder, Op, resolver_table, type_name_table};
use r#enum::encode_enum_ops;
use proc_macro2::{Delimiter, Group, Literal, Punct, Spacing, TokenStream, TokenTree};
use quote::{ToTokens, format_ident, quote};
use r#struct::{ContainerItems, container_has_reference, decode_items, encode_struct};
use syn::{Data, DeriveInput, GenericParam, Token, punctuated::Punctuated};

use crate::derive::attr::parse::{Emit, invisible, parse_skip_default_generic, unraw_raw_ident};

use self::generics::{
    BuildKind, ResolvedTy, TypeScan, add_type_to_where_clause, all_type_param_idents,
    fallback_placeholder_ident, generics_with_ident_and_bounds_only, generics_with_ident_only,
    pack_placeholder_name, path_type, resolve_ty_spec, rewrite_generics_with_placeholders,
    shares_field_isolation, type_with_inferred_ref_lifetimes, used_type_params,
};
use self::serde::{ContainerRuntimeAttrs, Conversions};

pub(crate) mod attr;
mod bytecode;
mod r#enum;
mod field;
mod generics;
mod input;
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
const GENERIC_HAS_DEFAULTS: u8 = 1 << 3;

/// The generic context a container's runtime attributes are lowered in.
///
/// A `serde(from)`/`try_from`/`into` conversion type may mention the container's
/// type parameters, so it is resolved exactly like a field type: through the
/// declaration/concrete substitution of the build it lands in.
pub(crate) type GenericsContext<'a> = (&'a [&'a syn::Ident], &'a [&'a syn::Ident], BuildKind);

/// The paths the generated code uses.
///
/// Almost all of a derive's output lands in the body of `fn definition`, which
/// refers to `Type` and `__internal` several thousand times across a crate.
/// That body therefore imports them under two short aliases (`__T`, `__S`) and
/// uses those everywhere, instead of repeating `<crate>::` and the module path
/// at every reference.
///
/// The aliases live in `fn definition`'s body only. The `impl` header (and its
/// `where` clause) and the collected registration keep [`Names::crate_ref`], so
/// a compiler message a user sees never names one of them.
pub(crate) struct Names {
    /// The real path of the `specta` crate.
    pub(crate) crate_ref: syn::Path,
    /// The aliased `Type` trait (`__T`). Both aliases are single-segment
    /// paths, so they are idents: `parse_quote!` would lex and re-parse a token
    /// stream per name, which is an order of magnitude more work than
    /// `Ident::new`.
    pub(crate) ty: syn::Ident,
    /// The aliased `__internal` module (`__S`).
    pub(crate) internal: syn::Ident,
}

/// A single-segment identifier rooted at the call site.
fn call_site_ident(name: &str) -> syn::Ident {
    syn::Ident::new(name, proc_macro2::Span::call_site())
}

impl Names {
    fn new(crate_ref: syn::Path) -> Self {
        Self {
            crate_ref,
            ty: call_site_ident("__T"),
            internal: call_site_ident("__S"),
        }
    }

    /// Writes the aliases `fn definition`'s body imports: `__T` when it
    /// names a resolver, `__S` when it names a placeholder (only generic
    /// containers do).
    ///
    /// Written as trees straight into `out` (see `invisible`); only the
    /// `{...}` of a two-alias import is a group of its own.
    fn imports(&self, out: &mut TokenStream, needs_ty: bool, needs_internal: bool) {
        let alias = |out: &mut TokenStream, name: &str, alias: &syn::Ident| {
            out.extend([
                TokenTree::Ident(call_site_ident(name)),
                TokenTree::Ident(call_site_ident("as")),
                TokenTree::Ident(alias.clone()),
            ]);
        };
        let mut tree = TokenStream::new();
        match (needs_ty, needs_internal) {
            (false, false) => return,
            (true, false) => alias(&mut tree, "Type", &self.ty),
            (false, true) => alias(&mut tree, "__internal", &self.internal),
            (true, true) => {
                let mut group = TokenStream::new();
                alias(&mut group, "Type", &self.ty);
                group.extend([TokenTree::Punct(Punct::new(',', Spacing::Alone))]);
                alias(&mut group, "__internal", &self.internal);
                tree.extend([TokenTree::Group(Group::new(Delimiter::Brace, group))]);
            }
        }
        out.extend([TokenTree::Ident(call_site_ident("use"))]);
        self.crate_ref.to_tokens(out);
        out.extend([
            TokenTree::Punct(Punct::new(':', Spacing::Joint)),
            TokenTree::Punct(Punct::new(':', Spacing::Alone)),
        ]);
        out.extend(tree);
        out.extend([TokenTree::Punct(Punct::new(';', Spacing::Alone))]);
    }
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
    let parsed = input::parse(input)?;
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
    let ty_trait = &names.ty;

    let ident = Emit(|out: &mut TokenStream| match &container_attrs.remote {
        Some(remote) => out.extend([invisible(remote.clone())]),
        None => raw_ident.to_tokens(out),
    });
    let name = unraw_raw_ident(raw_ident);

    // Every item's attributes are decoded once here. The type-parameter scan and
    // both datatype builds read the same `FieldAttr`/`VariantAttr`, and for a
    // generic container that used to mean parsing every attribute three times.
    //
    // The scan runs before the container attributes are lowered: a serde
    // conversion type resolves through the same generic context a field type
    // does, so the context has to exist first.
    let items = decode_items(&container_attrs, data)?;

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

    // Whether a container attribute resolves a user type naming one of the
    // parameters. Only a serde `from`/`try_from`/`into` conversion can: it
    // records the resolved type as a `DataType`, so a build at the placeholder
    // parameters would record the placeholder instead of the argument. Every
    // other attribute is a string or a flag, so both builds record the same
    // value and the declaration can be built from the concrete one.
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

    // `#[specta(bound = "")]` erases the parameters from the exported
    // declaration: without the `Type` bound they cannot be resolved as arguments,
    // so the container is shaped like a non-generic one. Field types still
    // resolve as written, which is what lets a wrapper erase the parameter.
    let erase_generics = container_attrs.bound.as_ref().is_some_and(Vec::is_empty);

    // A container with no type parameters at all (or erased ones), no const
    // parameter, and no container-wide inline request collapses to a single
    // `__define` call. That call enters the empty
    // substitution scope a non-generic container needs by itself (issue #609).
    let uses_define_named =
        (!has_type_param || erase_generics) && !has_const_param && !container_attrs.inline;

    let needs_declaration = !used_generic_types.is_empty() && !erase_generics;

    // When the placeholders can stand in for every parameter, the declaration is
    // exactly the concrete body instantiated at the placeholder types: a
    // placeholder's own definition *is* its `Generic`. That saves encoding the
    // declaration body a second time: it reuses the concrete body's bytecode
    // with the placeholder resolvers.
    //
    // This needs a parameter that no declared bound can make a field type
    // require (see `resolve_ty_spec`), no const parameter (`[T; N]` names it),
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

    // `#[specta(type = ..)]` replaces the struct/enum node the container
    // attributes are normally written to, so they are written to the declaration
    // instead, with the same lowering. Which of them still apply to the replaced
    // shape is the format's decision, not the derive's. The declaration is also
    // marked as overridden, so a format can tell the body isn't the shape the
    // type's own (de)serialize impls use, even when there are no serde attributes.
    // `#[specta(transparent)]` without serde's exports the one field as a
    // newtype, which isn't the struct serde reads unless it is one.
    let decl_attrs: Vec<Op> = if container_attrs.r#type.is_some() {
        let mut entries = vec![Op::AB("specta:type_override")];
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
        vec![Op::AB("specta:type_override")]
    } else {
        Vec::new()
    };

    // Lowering is per build: a serde `from`/`try_from`/`into` conversion type may
    // name a type parameter and its recorded value is a `DataType`, so the
    // declaration build has to resolve the placeholder form while the concrete
    // build resolves the real argument. One shared table would bake whichever
    // resolution it was built with into both.
    let lower_container_attrs = |build: BuildKind| -> ContainerRuntimeAttrs {
        if container_attrs.r#type.is_some() {
            // `#[specta(type = ...)]` replaces the container shape, so the
            // shape-level attributes have nothing to attach to. The
            // declaration keeps its name and rename; tagging, conversion and
            // field rules described the replaced shape.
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
    let deprecated = deprecated_op(container_attrs.common.deprecated.as_ref());

    // The body ops of one build: a header op, then the fields or variants.
    let encode_body = |build: BuildKind,
                       container_runtime_attrs: &ContainerRuntimeAttrs|
     -> syn::Result<Encoder> {
        let mut encoder = Encoder::default();
        if let Some(container_ty) = &container_attrs.r#type {
            let container_ty = type_with_inferred_ref_lifetimes(container_ty);
            encoder.op(&match resolve_ty_spec(
                &names,
                &container_ty,
                used_generic_types,
                &bounded,
                build,
            ) {
                ResolvedTy::Plain { ty, isolate } => {
                    Op::O(ty, if isolate { FIELD_ISOLATE } else { 0 })
                }
                ResolvedTy::DeclRoot { decl_ty, slots } => Op::OD(decl_ty.clone(), decl_ty, slots),
            });
            return Ok(encoder);
        }

        let ops = match (data, &items) {
            (Data::Struct(data), ContainerItems::Struct(items)) => encode_struct(
                &names,
                &container_attrs,
                container_runtime_attrs,
                data,
                items,
                used_generic_types,
                &bounded,
                build,
                has_lifetimes,
            )?,
            (Data::Enum(data), ContainerItems::Enum(items)) => encode_enum_ops(
                &names,
                &container_attrs,
                container_runtime_attrs,
                data,
                items,
                used_generic_types,
                &bounded,
                build,
                has_lifetimes,
            )?,
            _ => unreachable!(),
        };
        encoder.ops(&ops);
        Ok(encoder)
    };

    // A declaration is identified by the address of a `static mut _M: u8`
    // declared inside `fn definition` (unless it opts into a shared key).
    // Because a static inside a function body does not depend on enclosing
    // generics, a generic type shares one identity across all instantiations
    // while each `macro_rules!` expansion gets its own. A writable static is
    // never merged with another, even under LTO or identical-code folding, and
    // `&raw const` takes its address without `unsafe`. A `u8` with a literal
    // initializer is also far cheaper for rustc to check and evaluate than a
    // `static` built by a `const fn`.
    //
    // Everything else is one bytecode string (see `bytecode.rs`) plus the `fn`
    // pointers it refers to.
    //
    // Every fragment below is interpolated as trees or written by `Emit`
    // straight into the stream being built (see `invisible`).
    let zero = Literal::u8_unsuffixed(0);
    // The bytecode and the declaration's path (`module_path::Name`, also its
    // diagnostic label) travel as one string. Arguments past the eighth
    // register are passed on the stack, so folding the two `&str`s into one
    // keeps every call site's codegen small. The bytecode comes first, prefixed
    // with its length, because only `concat!` knows where the module path ends.
    let source = |code: &str| {
        let prefix = format!("{}:{code}", code.len());
        let suffix = format!("::{name}");
        [
            TokenTree::Ident(call_site_ident("concat")),
            TokenTree::Punct(Punct::new('!', Spacing::Alone)),
            TokenTree::Group(Group::new(
                Delimiter::Parenthesis,
                quote!(#prefix, module_path!(), #suffix),
            )),
        ]
    };
    let body = if uses_define_named {
        // Any key first (the runtime needs only that before a cache hit), then
        // the docs, the declaration prefix (deprecation, attributes) and the body.
        let mut encoder = Encoder::default();
        if let Some(identity) = &container_attrs.identity {
            encoder.op(&Op::Key(identity.key.clone(), identity.version));
        }
        encoder.str(docs);
        encoder.ops(deprecated.as_slice());
        encoder.ops(&decl_attrs);
        encoder.append(encode_body(BuildKind::Concrete, &concrete_container_attrs)?);

        let source = source(&encoder.code);
        let fns = Emit(|out: &mut TokenStream| resolver_table(out, &encoder.fns, ty_trait));
        let imports =
            Emit(|out: &mut TokenStream| names.imports(out, !encoder.fns.is_empty(), false));
        let call = if encoder.tns.is_empty() {
            quote!(types.__define(&raw const _M, #(#source)*, #fns))
        } else {
            let tns = Emit(|out: &mut TokenStream| type_name_table(out, &encoder.tns));
            quote!(types.__define_tn(&raw const _M, #(#source)*, #fns, #tns))
        };
        Group::new(
            Delimiter::Brace,
            quote! {
                #imports
                static mut _M: u8 = #zero;
                #call
            },
        )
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

        // `params` is the per-parameter list `Types::__define_generic` resolves on
        // every call; `generic_defs` is the declaration's generic list. A
        // parameter the implementation does not resolve is stepped over in place
        // (`S`) so the parameters after it stay aligned (issue #609).
        let mut params = Encoder::default();
        let mut param_count = 0;
        let mut generic_defs = Encoder::default();
        let mut generic_def_count = 0;

        if !erase_generics {
            let all_params = has_generic_default.then(|| all_type_param_idents(generics));

            for param in &generics.params {
                let GenericParam::Type(t) = param else {
                    continue;
                };

                let i = &t.ident;
                let used = used_generic_types.contains(&i);
                // Most parameters carry no attributes at all, so skip parsing them.
                let skip_default = if t.attrs.is_empty() {
                    false
                } else {
                    parse_skip_default_generic(&t.attrs)?
                };

                param_count += 1;
                if !used {
                    params.tag('S');
                    if skip_default {
                        // Only this branch and the resolved one below name the
                        // parameter as a string; a parameter the implementation
                        // skips and does not declare never needs one.
                        generic_defs.tag('P');
                        generic_defs.str(&i.to_string());
                        generic_def_count += 1;
                    }
                    continue;
                }

                let i_str = i.to_string();
                params.tag('R');
                params.str(&i_str);
                let param_ty = path_type(syn::Path::from(i.clone()));
                params.tns.push(param_ty.clone());
                params.fns.push(param_ty);

                generic_def_count += 1;
                let default = match (&t.default, skip_default) {
                    (Some((_, default)), false) if has_generic_default => Some(default),
                    _ => None,
                };
                let Some(default) = default else {
                    generic_defs.tag('P');
                    generic_defs.str(&i_str);
                    continue;
                };

                // The declaration omits parameters the type does not use, so a
                // default that references one of them cannot be represented.
                // Dropping the default avoids emitting a dangling name or requiring
                // a `Type` bound for a parameter that is not exported;
                // `generic_defaults_do_not_reference_erased_parameters` covers it.
                let erased_default = TypeScan::of(default, all_params.as_deref().unwrap_or(&[]))
                    .mentioned()
                    .iter()
                    .any(|param| !used_generic_types.contains(param));
                if erased_default {
                    generic_defs.tag('P');
                    generic_defs.str(&i_str);
                    continue;
                }

                // A default may reference another parameter (`U = T`), so resolve
                // it with the same placeholder rewriting.
                let default = type_with_inferred_ref_lifetimes(default);
                match resolve_ty_spec(
                    &names,
                    &default,
                    used_generic_types,
                    &bounded,
                    BuildKind::Declaration,
                ) {
                    ResolvedTy::Plain { ty, isolate } => {
                        generic_defs.tag('D');
                        generic_defs.str(&i_str);
                        generic_defs.num(if isolate { FIELD_ISOLATE.into() } else { 0 });
                        generic_defs.fns.push(ty);
                    }
                    ResolvedTy::DeclRoot { decl_ty, slots } => {
                        generic_defs.tag('R');
                        generic_defs.str(&i_str);
                        generic_defs.tns.push(decl_ty.clone());
                        generic_defs.fns.push(decl_ty);
                        generic_defs.slots(&slots);
                    }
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
        if has_generic_default {
            gflags |= GENERIC_HAS_DEFAULTS;
        }

        // The rest of what does not depend on the concrete arguments: generic
        // list, docs, deprecation and declaration attributes.
        let mut meta = Encoder::default();
        meta.num(generic_def_count);
        meta.append(generic_defs);
        meta.str(docs);
        match &deprecated {
            Some(op) => meta.op(op),
            None => meta.tag('-'),
        }
        meta.ops(&decl_attrs);

        let concrete = encode_body(BuildKind::Concrete, &concrete_container_attrs)?;

        // When the placeholders can stand in for every parameter, the
        // declaration is exactly the concrete body instantiated at the
        // placeholder types: a placeholder's own definition *is* its `Generic`.
        // That reuses the concrete body's bytecode with the placeholder
        // resolvers.
        let use_placeholder_body = declaration_from_placeholders
            && !has_lifetimes
            && !container_has_reference(&container_attrs, data, &items);

        // Whether the declaration's resolvers differ from the concrete ones.
        let mut rewritten = false;
        let declaration = if use_placeholder_body {
            let mut to_placeholders = |ty: &syn::Type| {
                let (ty, changed) = rewrite_generics_with_placeholders(s, ty, &placeholder_params);
                rewritten |= changed;
                ty
            };
            let fns = concrete.fns.iter().map(&mut to_placeholders).collect();
            let tns = concrete.tns.iter().map(&mut to_placeholders).collect();
            Some(Encoder {
                code: concrete.code.clone(),
                fns,
                tns,
            })
        } else if !needs_declaration {
            None
        } else {
            let decl_container_attrs = if container_names_param {
                lower_container_attrs(BuildKind::Declaration)
            } else {
                concrete_container_attrs
            };
            Some(encode_body(BuildKind::Declaration, &decl_container_attrs)?)
        };

        // Flags, key and parameters first: they are all a lookup of a completed
        // declaration reads.
        let mut encoder = Encoder::default();
        encoder.num(gflags.into());
        match &container_attrs.identity {
            Some(identity) => {
                encoder.tag('K');
                encoder.str(&identity.key);
                encoder.num(identity.version as usize);
            }
            None => encoder.tag('-'),
        }
        encoder.num(param_count);
        encoder.append(params);
        encoder.section(meta);
        let same_code = declaration
            .as_ref()
            .is_none_or(|declaration| declaration.code == concrete.code);
        // A declaration built from its own `BuildKind::Declaration` encoding
        // always gets its own resolvers, even when they happen to match.
        let same_fns = declaration.is_none() || (use_placeholder_body && !rewritten);
        encoder.section(concrete);
        match declaration {
            _ if same_code && same_fns => encoder.tag('='),
            Some(declaration) if same_code => {
                encoder.tag('~');
                encoder.fns.extend(declaration.fns);
                encoder.tns.extend(declaration.tns);
            }
            Some(declaration) => encoder.section(declaration),
            None => unreachable!("an absent declaration reuses the concrete body"),
        }

        let source = source(&encoder.code);
        let fns = Emit(|out: &mut TokenStream| resolver_table(out, &encoder.fns, ty_trait));
        let tns = Emit(|out: &mut TokenStream| type_name_table(out, &encoder.tns));
        let needs_ty = !encoder.fns.is_empty() || !build_placeholders.is_empty();
        let imports = Emit(|out: &mut TokenStream| names.imports(out, needs_ty, true));
        let build_placeholders = Emit(|out: &mut TokenStream| {
            if !build_placeholders.is_empty() {
                out.extend([invisible(build_placeholders.clone())]);
            }
        });
        Group::new(
            Delimiter::Brace,
            quote! {
                #imports
                #build_placeholders
                static mut _M: u8 = #zero;
                types.__define_generic(&raw const _M, #(#source)*, &(#fns, #tns))
            },
        )
    };
    let bounds = Emit(|out: &mut TokenStream| generics_with_ident_and_bounds_only(out, generics));
    let type_args = Emit(|out: &mut TokenStream| generics_with_ident_only(out, generics));
    let where_bound = add_type_to_where_clause(
        crate_ref,
        generics,
        container_attrs.bound.as_deref(),
        used_generic_types,
    );

    // A declaration with generic parameters is not collected. The `()`
    // placeholders this used to register broke any parameter with a real
    // bound (`(): Display` does not hold), and a const parameter cannot be
    // guessed at all; the application registers the instantiations it
    // actually exports.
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

    // The aliases are imported into the body, so this signature — which is
    // checked against the trait's — keeps the real paths.
    Ok(quote! {
        #[automatically_derived]
        #allow_deprecated
        impl #bounds #crate_ref::Type for #ident #type_args #where_bound {
            fn definition(types: &mut #crate_ref::Types) -> #crate_ref::datatype::DataType #body
        }

        #collect
    })
}

fn attr_allows_deprecated(attr: &syn::Attribute) -> bool {
    let Some(name) = attr.path().get_ident().map(ToString::to_string) else {
        return false;
    };
    name == "deprecated"
        || (name == "allow" || name == "expect")
            && attr
                .parse_args_with(Punctuated::<syn::Meta, Token![,]>::parse_terminated)
                .is_ok_and(|lints| lints.iter().any(|lint| lint.path().is_ident("deprecated")))
}

/// Whether the derived items allow `deprecated`, which the user cannot do for
/// them. Like serde's derive, that is when the container, one of its variants
/// or one of its fields is `#[deprecated]` or allows `deprecated` (with
/// `allow` or `expect`), so a deprecated path the user names elsewhere (e.g.
/// `#[specta(type = ...)]`) still warns.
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
