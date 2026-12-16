use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, quote};
use std::borrow::Cow;
use syn::{
    ConstParam, Data, GenericParam, Generics, LifetimeParam, Path, Type, TypeParam, WhereClause,
    visit::{self, Visit},
    visit_mut::{self, VisitMut},
};

use super::{
    Names,
    r#struct::{ContainerItems, FieldInfo},
};

pub(crate) fn generics_with_ident_and_bounds_only(generics: &Generics) -> Option<TokenStream> {
    (!generics.params.is_empty())
        .then(|| {
            use GenericParam::*;
            generics.params.iter().map(|param| match param {
                Type(TypeParam {
                    ident,
                    colon_token,
                    bounds,
                    ..
                }) => quote!(#ident #colon_token #bounds),
                Lifetime(LifetimeParam {
                    lifetime,
                    colon_token,
                    bounds,
                    ..
                }) => quote!(#lifetime #colon_token #bounds),
                Const(ConstParam {
                    const_token,
                    ident,
                    colon_token,
                    ty,
                    ..
                }) => quote!(#const_token #ident #colon_token #ty),
            })
        })
        .map(|gs| quote!(<#(#gs),*>))
}

pub(crate) fn generics_with_ident_only(generics: &Generics) -> Option<TokenStream> {
    (!generics.params.is_empty())
        .then(|| {
            use GenericParam::*;

            generics.params.iter().map(|param| match param {
                Type(TypeParam { ident, .. }) | Const(ConstParam { ident, .. }) => quote!(#ident),
                Lifetime(LifetimeParam { lifetime, .. }) => quote!(#lifetime),
            })
        })
        .map(|gs| quote!(<#(#gs),*>))
}

/// `crate_ref::Type`.
fn type_bound_path(crate_ref: &Path) -> Path {
    let mut path = crate_ref.clone();
    path.segments.push(syn::PathSegment::from(syn::Ident::new(
        "Type",
        Span::call_site(),
    )));
    path
}

/// A `where` clause from the given predicates.
fn where_clause(predicates: impl IntoIterator<Item = syn::WherePredicate>) -> WhereClause {
    WhereClause {
        where_token: Default::default(),
        predicates: predicates.into_iter().collect(),
    }
}

/// The `#ident: #bound` predicate.
fn param_predicate(ident: &syn::Ident, bound: syn::TypeParamBound) -> syn::WherePredicate {
    syn::WherePredicate::Type(syn::PredicateType {
        lifetimes: None,
        bounded_ty: Type::Path(syn::TypePath {
            qself: None,
            path: Path::from(ident.clone()),
        }),
        colon_token: Default::default(),
        bounds: std::iter::once(bound).collect(),
    })
}

/// The `Type` bound of `crate_ref`.
fn type_bound(crate_ref: &Path) -> syn::TypeParamBound {
    syn::TypeParamBound::Trait(syn::TraitBound {
        paren_token: None,
        modifier: syn::TraitBoundModifier::None,
        lifetimes: None,
        path: type_bound_path(crate_ref),
    })
}

/// Replaces explicit non-`'static` lifetimes on `&'a T` references with `'_`.
///
/// Type-argument lifetimes (like `'a` in `Borrowed<'a, T>`) are left untouched
/// because the generated descriptors live directly inside `fn definition`, where
/// every container lifetime and bound is already in scope. Rewriting a
/// reference's own lifetime to `'_` avoids introducing a spurious `T: 'a`
/// obligation when a `#[specta(type = &'a T)]` override names a lifetime that
/// the container's real fields do not bind to `T`.
pub(crate) fn type_with_inferred_ref_lifetimes(ty: &Type) -> Cow<'_, Type> {
    if let Type::Path(path) = ty
        && path.qself.is_none()
        && path
            .path
            .segments
            .iter()
            .all(|seg| matches!(seg.arguments, syn::PathArguments::None))
    {
        return Cow::Borrowed(ty);
    }

    struct Finder {
        found: bool,
    }
    impl<'ast> Visit<'ast> for Finder {
        fn visit_type_reference(&mut self, reference: &'ast syn::TypeReference) {
            if reference
                .lifetime
                .as_ref()
                .is_some_and(|lt| lt.ident != "_" && lt.ident != "static")
            {
                self.found = true;
                return;
            }
            visit::visit_type_reference(self, reference);
        }
    }

    let mut finder = Finder { found: false };
    finder.visit_type(ty);
    if !finder.found {
        return Cow::Borrowed(ty);
    }

    struct Rewriter;
    impl VisitMut for Rewriter {
        fn visit_type_reference_mut(&mut self, reference: &mut syn::TypeReference) {
            if let Some(lifetime) = &mut reference.lifetime
                && lifetime.ident != "_"
                && lifetime.ident != "static"
            {
                *lifetime = syn::Lifetime::new("'_", lifetime.apostrophe);
            }
            visit_mut::visit_type_reference_mut(self, reference);
        }
    }

    let mut ty = ty.clone();
    Rewriter.visit_type_mut(&mut ty);
    Cow::Owned(ty)
}

/// Whether `ty` contains any `&T` reference node (whose elided lifetime would
/// default to `'static` inside a `const` item and reject non-`'static` generic args).
pub(crate) fn type_has_reference(ty: &Type) -> bool {
    struct RefFinder {
        found: bool,
    }
    impl<'ast> Visit<'ast> for RefFinder {
        fn visit_type_reference(&mut self, _: &'ast syn::TypeReference) {
            self.found = true;
        }
    }

    let mut finder = RefFinder { found: false };
    finder.visit_type(ty);
    finder.found
}

pub(crate) fn all_type_param_idents(generics: &Generics) -> Vec<&syn::Ident> {
    generics
        .params
        .iter()
        .filter_map(|gp| match gp {
            GenericParam::Type(ty) => Some(&ty.ident),
            _ => None,
        })
        .collect()
}

/// The type parameters of the container that its fields mention, plus whether
/// any field type is opaque (a `macro!`/`Verbatim` node whose expansion the
/// derive cannot see).
pub(crate) struct UsedTypeParams<'a> {
    /// Borrowed from the container's `Generics`, which outlives every use.
    pub idents: Vec<&'a syn::Ident>,
    /// An opaque field mentions every parameter and can never be rewritten to a
    /// placeholder.
    pub opaque: bool,
}

// Code adopted from ts-rs. Thanks to it's original author!
pub(crate) fn used_type_params<'a>(
    generics: &'a Generics,
    data: &Data,
    container_type: Option<&Type>,
    items: &ContainerItems,
    conversions: &[&Type],
) -> syn::Result<UsedTypeParams<'a>> {
    let all_generic_type_idents = all_type_param_idents(generics);

    if all_generic_type_idents.is_empty() {
        return Ok(UsedTypeParams {
            idents: Vec::new(),
            opaque: false,
        });
    }

    let mut visitor = TypeScan::new(&all_generic_type_idents);

    if let Some(container_type) = container_type {
        visitor.visit_type(container_type);
    } else {
        match (data, items) {
            (Data::Struct(data), ContainerItems::Struct(items)) => {
                for (field, item) in data.fields.iter().zip(items) {
                    visit_field_type(&mut visitor, field, item);
                }
            }
            (Data::Enum(data), ContainerItems::Enum(items)) => {
                for (variant, item) in data.variants.iter().zip(items) {
                    if item.attrs.skip {
                        continue;
                    }

                    if let Some(ty) = &item.attrs.r#type {
                        visitor.visit_type(ty);
                    } else {
                        for (field, item) in variant.fields.iter().zip(&item.fields) {
                            visit_field_type(&mut visitor, field, item);
                        }
                    }
                }
            }
            _ => {}
        }

        // A `serde(from)`/`try_from`/`into` conversion is resolved like a field
        // type, so the parameters it names are used even when no exported field
        // mentions them.
        for conversion in conversions {
            visitor.visit_type(conversion);
        }
    }

    if let Some(err) = visitor.unsupported_associated_item {
        return Err(err);
    }

    Ok(UsedTypeParams {
        idents: visitor.mentioned(),
        opaque: visitor.opaque,
    })
}

/// Packs a 1..=16 byte UTF-8 generic parameter name little-endian into a `u128`.
/// Returns `None` if the name does not fit (falling back to a local `struct __P{i}`).
pub(crate) fn pack_placeholder_name(name: &str) -> Option<u128> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 16 || bytes.contains(&0) {
        return None;
    }
    let mut buf = [0u8; 16];
    buf[..bytes.len()].copy_from_slice(bytes);
    Some(u128::from_le_bytes(buf))
}

/// The fallback local placeholder type name for a parameter whose name exceeds 16 bytes.
pub(crate) fn fallback_placeholder_ident(index: usize) -> syn::Ident {
    quote::format_ident!("__P{}", index)
}

/// The placeholder `syn::Path` for generic parameter `ident` at `index`:
/// `__S::PH<N>` for names up to 16 bytes, or local `__P{index}` otherwise.
pub(crate) fn placeholder_path(
    internal: &syn::Ident,
    ident: &syn::Ident,
    index: usize,
) -> syn::Path {
    let name = ident.to_string();
    if let Some(packed) = pack_placeholder_name(&name) {
        let mut segments = syn::punctuated::Punctuated::new();
        segments.push(syn::PathSegment::from(internal.clone()));
        let mut args = syn::punctuated::Punctuated::new();
        args.push(syn::GenericArgument::Const(syn::Expr::Lit(syn::ExprLit {
            attrs: Vec::new(),
            lit: syn::Lit::Int(syn::LitInt::from(proc_macro2::Literal::u128_unsuffixed(
                packed,
            ))),
        })));
        segments.push(syn::PathSegment {
            ident: syn::Ident::new("PH", Span::call_site()),
            arguments: syn::PathArguments::AngleBracketed(syn::AngleBracketedGenericArguments {
                colon2_token: None,
                lt_token: Default::default(),
                args,
                gt_token: Default::default(),
            }),
        });
        syn::Path {
            leading_colon: None,
            segments,
        }
    } else {
        syn::Path::from(fallback_placeholder_ident(index))
    }
}

/// Emits the placeholder type tokens (`__S::PH<N>` or `__P{index}`) directly without
/// building a `syn::Path`.
pub(crate) fn placeholder_tokens(
    internal: &syn::Ident,
    ident: &syn::Ident,
    index: usize,
) -> TokenStream {
    let name = ident.to_string();
    if let Some(packed) = pack_placeholder_name(&name) {
        let lit = proc_macro2::Literal::u128_unsuffixed(packed);
        quote!(#internal::PH<#lit>)
    } else {
        let fallback = fallback_placeholder_ident(index);
        quote!(#fallback)
    }
}

/// Rewrites single-segment paths that name one of `params` to their
/// placeholder type, so the declaration is built with `Generic` placeholders
/// instead of the concrete arguments. Also reports whether any path named one
/// of `params`.
pub(crate) fn rewrite_generics_with_placeholders(
    internal: &syn::Ident,
    ty: &Type,
    params: &[&syn::Ident],
) -> (Type, bool) {
    struct Rewrite<'a> {
        internal: &'a syn::Ident,
        params: &'a [&'a syn::Ident],
        rewritten: bool,
    }

    impl VisitMut for Rewrite<'_> {
        fn visit_type_path_mut(&mut self, node: &mut syn::TypePath) {
            if node.qself.is_none()
                && node.path.leading_colon.is_none()
                && node.path.segments.len() == 1
            {
                let ident = &node.path.segments[0].ident;
                if let Some(index) = self.params.iter().position(|param| *param == ident) {
                    node.path = placeholder_path(self.internal, ident, index);
                    self.rewritten = true;
                }
            }
            syn::visit_mut::visit_type_path_mut(self, node);
        }
    }

    let mut ty = ty.clone();
    let mut visitor = Rewrite {
        internal,
        params,
        rewritten: false,
    };
    visitor.visit_type_mut(&mut ty);
    (ty, visitor.rewritten)
}

/// Whether the container's entire body already runs inside a single empty
/// substitution scope shared by all of its fields.
pub(crate) fn shares_field_isolation(used_generic_types: &[&syn::Ident]) -> bool {
    used_generic_types.is_empty()
}

/// One walk over a field type, reporting which of the enclosing generic
/// parameters it mentions and whether it contains a node the derive can't see
/// into.
pub(crate) struct TypeScan<'c, 'i> {
    candidates: &'c [&'i syn::Ident],
    mentioned: Mentioned,
    pub(crate) opaque: bool,
    unsupported_associated_item: Option<syn::Error>,
}

enum Mentioned {
    Mask(u64),
    Wide(Vec<bool>),
}

impl Mentioned {
    fn new(len: usize) -> Self {
        if len <= u64::BITS as usize {
            Self::Mask(0)
        } else {
            Self::Wide(vec![false; len])
        }
    }

    fn set(&mut self, index: usize) {
        match self {
            Self::Mask(mask) => *mask |= 1 << index,
            Self::Wide(bits) => bits[index] = true,
        }
    }

    fn get(&self, index: usize) -> bool {
        match self {
            Self::Mask(mask) => mask & (1 << index) != 0,
            Self::Wide(bits) => bits[index],
        }
    }

    fn any(&self) -> bool {
        match self {
            Self::Mask(mask) => *mask != 0,
            Self::Wide(bits) => bits.iter().any(|mentioned| *mentioned),
        }
    }
}

impl<'c, 'i> TypeScan<'c, 'i> {
    fn new(candidates: &'c [&'i syn::Ident]) -> Self {
        Self {
            candidates,
            mentioned: Mentioned::new(candidates.len()),
            opaque: false,
            unsupported_associated_item: None,
        }
    }

    pub fn of(ty: &Type, candidates: &'c [&'i syn::Ident]) -> Self {
        let mut scan = Self::new(candidates);
        if !candidates.is_empty() {
            scan.visit_type(ty);
        }
        scan
    }

    pub(crate) fn mentions_nothing(&self) -> bool {
        !self.opaque && !self.mentioned.any()
    }

    pub fn mentioned(&self) -> Vec<&'i syn::Ident> {
        self.candidates
            .iter()
            .enumerate()
            .filter(|(index, _)| self.opaque || self.mentioned.get(*index))
            .map(|(_, ident)| *ident)
            .collect()
    }

    fn candidate_index(&self, ident: &syn::Ident) -> Option<usize> {
        self.candidates
            .iter()
            .position(|candidate| *candidate == ident)
    }

    fn reject_unsupported_associated_path(
        &mut self,
        path: &syn::Path,
        qself: &Option<syn::QSelf>,
        tokens: &impl ToTokens,
    ) {
        let direct_associated_item = path
            .segments
            .first()
            .is_some_and(|first| self.candidate_index(&first.ident).is_some())
            && path.segments.len() > 1;

        let qualified_associated_item = qself
            .as_ref()
            .and_then(|qself| match qself.ty.as_ref() {
                syn::Type::Path(syn::TypePath { qself: None, path }) => path.segments.first(),
                _ => None,
            })
            .is_some_and(|first| self.candidate_index(&first.ident).is_some());

        if direct_associated_item || qualified_associated_item {
            self.unsupported_associated_item.get_or_insert_with(|| {
                syn::Error::new_spanned(
                    tokens,
                    "specta: associated types or constants on generic parameters are not supported",
                )
            });
        }
    }
}

impl Visit<'_> for TypeScan<'_, '_> {
    fn visit_type_path(&mut self, node: &syn::TypePath) {
        self.reject_unsupported_associated_path(&node.path, &node.qself, node);

        if node.qself.is_none()
            && node.path.leading_colon.is_none()
            && node.path.segments.len() == 1
            && let Some(index) = self.candidate_index(&node.path.segments[0].ident)
        {
            self.mentioned.set(index);
        }

        visit::visit_type_path(self, node);
    }

    fn visit_expr_path(&mut self, node: &syn::ExprPath) {
        self.reject_unsupported_associated_path(&node.path, &node.qself, node);

        visit::visit_expr_path(self, node);
    }

    fn visit_type(&mut self, node: &syn::Type) {
        match node {
            syn::Type::Macro(_) | syn::Type::Verbatim(_) => self.opaque = true,
            _ => visit::visit_type(self, node),
        }
    }
}

/// Which of a container's two datatype builds a field descriptor belongs to.
#[derive(Copy, Clone, PartialEq, Eq)]
pub(crate) enum BuildKind {
    Declaration,
    Concrete,
}

/// How a field, override, or conversion type is resolved inside a static descriptor.
pub(crate) enum ResolvedTy {
    /// `<#ty as __T>::definition`, optionally isolated in an empty substitution scope.
    Plain { ty: TokenStream, isolate: bool },
    /// Canonical declaration resolved via `define_root_with` (with optional slots).
    DeclRoot {
        decl_ty: TokenStream,
        slots: Vec<TokenStream>,
    },
}

/// Determines how `ty` is resolved in `build`.
pub(crate) fn resolve_ty_spec(
    names: &Names,
    ty: &Type,
    used_generic_types: &[&syn::Ident],
    bounded_params: &[&syn::Ident],
    build: BuildKind,
) -> ResolvedTy {
    let scan = TypeScan::of(ty, used_generic_types);

    if scan.mentions_nothing() {
        return ResolvedTy::Plain {
            ty: ty.to_token_stream(),
            isolate: !shares_field_isolation(used_generic_types),
        };
    }

    if build == BuildKind::Concrete {
        return ResolvedTy::Plain {
            ty: ty.to_token_stream(),
            isolate: false,
        };
    }

    // A bare generic parameter (`a: T`) in a declaration always resolves to
    // `DataType::Generic("T")` regardless of any trait bounds on `T`. Replacing
    // it with `PH<N>` skips `define_root` + substitution slots at both compile
    // time and runtime.
    if let Some(ident) = bare_param(ty, used_generic_types)
        && pack_placeholder_name(&ident.to_string()).is_some()
    {
        return ResolvedTy::Plain {
            ty: placeholder_tokens(&names.internal, ident, 0),
            isolate: false,
        };
    }

    let mentioned = scan.mentioned();
    let unbounded = used_generic_types
        .iter()
        .filter(|ident| !bounded_params.contains(*ident))
        .copied()
        .collect::<Vec<_>>();
    let bounded = mentioned
        .iter()
        .filter(|ident| bounded_params.contains(*ident))
        .copied()
        .collect::<Vec<_>>();

    let rewritten_ty = (!unbounded.is_empty())
        .then(|| rewrite_generics_with_placeholders(&names.internal, ty, &unbounded));
    let (declaration_ty, rewritten) = match &rewritten_ty {
        Some((ty, rewritten)) => (ty, *rewritten),
        None => (ty, false),
    };

    let substituted = if rewritten { bounded } else { mentioned };
    if substituted.is_empty() {
        return ResolvedTy::Plain {
            ty: declaration_ty.to_token_stream(),
            isolate: true,
        };
    }

    let slots = generic_substitution_slots(names, declaration_ty, &substituted, scan.opaque);

    ResolvedTy::DeclRoot {
        decl_ty: declaration_ty.to_token_stream(),
        slots,
    }
}

/// Builds static `__S::SL::*` substitution slots for the type arguments of `ty`.
pub(crate) fn generic_substitution_slots(
    names: &Names,
    ty: &Type,
    substituted: &[&syn::Ident],
    opaque: bool,
) -> Vec<TokenStream> {
    if opaque {
        return substituted
            .iter()
            .map(|ident| generic_slot(names, ident))
            .collect();
    }

    slots_for_type(names, ty, substituted)
}

fn slots_for_type(names: &Names, ty: &Type, substituted: &[&syn::Ident]) -> Vec<TokenStream> {
    if let Some(ident) = bare_param(ty, substituted) {
        return vec![generic_slot(names, ident)];
    }

    type_arguments(ty)
        .into_iter()
        .map(|argument| slot_for_argument(names, argument, substituted))
        .collect()
}

fn slot_for_argument(names: &Names, argument: &Type, substituted: &[&syn::Ident]) -> TokenStream {
    let s = &names.internal;

    if let Some(ident) = bare_param(argument, substituted) {
        return generic_slot(names, ident);
    }

    if TypeScan::of(argument, substituted).mentions_nothing() {
        return quote!(#s::SL::S);
    }

    let slots = slots_for_type(names, argument, substituted);
    quote!(#s::SL::N(&[#(#slots),*]))
}

fn generic_slot(names: &Names, ident: &syn::Ident) -> TokenStream {
    let s = &names.internal;
    let name = ident.to_string();
    quote!(#s::SL::G(::std::any::type_name::<#ident>, #name))
}

pub(crate) fn bare_param<'a>(ty: &Type, substituted: &[&'a syn::Ident]) -> Option<&'a syn::Ident> {
    let Type::Path(path) = ty else {
        return None;
    };

    if path.qself.is_some() || path.path.leading_colon.is_some() || path.path.segments.len() != 1 {
        return None;
    }

    let segment = path.path.segments.first()?;
    if !segment.arguments.is_empty() {
        return None;
    }

    substituted
        .iter()
        .find(|ident| ***ident == segment.ident)
        .copied()
}

fn type_arguments(ty: &Type) -> Vec<&Type> {
    match ty {
        Type::Path(path) if path.qself.is_none() => path
            .path
            .segments
            .last()
            .map(|segment| match &segment.arguments {
                syn::PathArguments::AngleBracketed(arguments) => arguments
                    .args
                    .iter()
                    .filter_map(|argument| match argument {
                        syn::GenericArgument::Type(ty) => Some(ty),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            })
            .unwrap_or_default(),
        Type::Reference(reference) => vec![&reference.elem],
        Type::Tuple(tuple) => tuple.elems.iter().collect(),
        Type::Slice(slice) => vec![&slice.elem],
        Type::Array(array) => vec![&array.elem],
        Type::Ptr(pointer) => vec![&pointer.elem],
        Type::Paren(paren) => vec![&paren.elem],
        Type::Group(group) => vec![&group.elem],
        _ => Vec::new(),
    }
}

fn visit_field_type(visitor: &mut TypeScan<'_, '_>, field: &syn::Field, info: &FieldInfo) {
    if !info.attrs.skip {
        visitor.visit_type(info.attrs.r#type.as_ref().unwrap_or(&field.ty));
    }
}

pub(crate) fn add_type_to_where_clause(
    crate_ref: &Path,
    generics: &Generics,
    custom_bounds: Option<&[syn::WherePredicate]>,
    used_generic_types: &[&syn::Ident],
) -> Option<WhereClause> {
    if custom_bounds.is_some() {
        return merge_custom_bounds(generics, custom_bounds);
    }

    if used_generic_types.is_empty() {
        return generics.where_clause.clone();
    }

    let bound = type_bound(crate_ref);
    let preds = used_generic_types
        .iter()
        .map(|ident| param_predicate(ident, bound.clone()));

    match &generics.where_clause {
        None => Some(where_clause(preds.collect::<Vec<_>>())),
        Some(w) => Some(where_clause(w.predicates.iter().cloned().chain(preds))),
    }
}

fn merge_custom_bounds(
    generics: &Generics,
    custom_bounds: Option<&[syn::WherePredicate]>,
) -> Option<WhereClause> {
    if let Some(predicates) = custom_bounds {
        if predicates.is_empty() {
            return generics.where_clause.clone();
        }

        return Some(match &generics.where_clause {
            None => where_clause(predicates.iter().cloned()),
            Some(w) => where_clause(w.predicates.iter().chain(predicates).cloned()),
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(names: &[&str]) -> Vec<syn::Ident> {
        names
            .iter()
            .map(|name| syn::Ident::new(name, Span::call_site()))
            .collect()
    }

    fn refs(idents: &[syn::Ident]) -> Vec<&syn::Ident> {
        idents.iter().collect()
    }

    fn mentioned(scan: &TypeScan<'_, '_>) -> Vec<String> {
        scan.mentioned()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    }

    fn parse(src: &str) -> Type {
        syn::parse_str(src).expect("test type should parse")
    }

    #[test]
    fn scan_reports_the_parameters_a_type_mentions() {
        let candidates = params(&["T", "U"]);
        let candidates = refs(&candidates);
        let scan = TypeScan::of(&parse("HashMap<String, U>"), &candidates);

        assert!(!scan.opaque);
        assert!(!scan.mentions_nothing());
        assert_eq!(mentioned(&scan), ["U"]);
    }

    #[test]
    fn scan_finds_nothing_when_no_parameter_is_mentioned() {
        let candidates = params(&["T", "U"]);

        assert!(TypeScan::of(&parse("Vec<String>"), &refs(&candidates)).mentions_nothing());
        assert!(TypeScan::of(&parse("(TU, u32)"), &refs(&candidates)).mentions_nothing());
    }

    #[test]
    fn scan_without_candidates_mentions_nothing() {
        assert!(TypeScan::of(&parse("Option<T>"), &[]).mentions_nothing());
    }

    #[test]
    fn scan_treats_opaque_types_as_mentioning_every_parameter() {
        let candidates = params(&["T", "U"]);
        let candidates = refs(&candidates);

        for ty in [
            parse("type_from_macro!(U)"),
            Type::Verbatim(quote!(some::verbatim::T)),
        ] {
            let scan = TypeScan::of(&ty, &candidates);
            assert!(scan.opaque);
            assert!(!scan.mentions_nothing());
            assert_eq!(mentioned(&scan), ["T", "U"]);
        }
    }

    #[test]
    fn scan_opacity_matches_the_placeholder_rewrite() {
        let internal = syn::Ident::new("__S", Span::call_site());
        let candidates = params(&["T"]);

        let ty = parse("Option<T>");
        assert!(!TypeScan::of(&ty, &refs(&candidates)).opaque);
        let (rewritten, rewritten_flag) =
            rewrite_generics_with_placeholders(&internal, &ty, &refs(&candidates));
        assert!(rewritten_flag);
        assert_eq!(
            rewritten.to_token_stream().to_string(),
            "Option < __S :: PH < 84 > >"
        );

        let ty = parse("type_from_macro!(T)");
        assert!(TypeScan::of(&ty, &refs(&candidates)).opaque);
        let (_, rewritten_flag) =
            rewrite_generics_with_placeholders(&internal, &ty, &refs(&candidates));
        assert!(!rewritten_flag);
    }
}
