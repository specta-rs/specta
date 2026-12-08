use std::{borrow::Cow, collections::HashMap};

use specta::{
    Types,
    datatype::{DataType, Fields, NamedDataType, NamedReference, NamedReferenceType, Reference},
};

/// Create a branded tuple struct type that exports to TypeScript with a custom name.
///
/// This macro generates a single-field tuple struct and implements the `Type` trait
/// for it, allowing you to create "branded" types that maintain distinct identities
/// in TypeScript.
///
/// # Examples
///
/// Basic usage:
/// ```ignore
/// branded!(pub struct AccountId(String));
/// ```
///
/// With custom TypeScript name:
/// ```ignore
/// branded!(pub struct AccountId(String) as "accountId");
/// ```
///
/// With attributes:
/// ```ignore
/// branded!(#[derive(Serialize)] pub struct UserId(String));
/// ```
///
/// With generics:
/// ```ignore
/// branded!(pub struct Id<T>(T) as "id");
/// ```
///
/// # Requirements
///
/// This macro requires that the `specta` crate is in scope and available as a dependency.
/// The expansion refers to it by the bare name `specta`, so it must be a direct dependency
/// under that name; a renamed or re-exported dependency will not resolve.
///
/// # Notes
///
/// - The struct must be a tuple struct with exactly one field
/// - The `as "name"` syntax is optional; if omitted, the struct name is used
/// - The type is registered as an inline declaration (like `#[specta(inline)]`)
///   that records its brand, so formats rewrite the payload and other exporters
///   render it as the plain payload
/// - Implementing [`Serialize`](https://docs.rs/serde/latest/serde/trait.Serialize.html)
///   is up to you, typically with a `#[derive]` in the attributes
#[macro_export]
macro_rules! branded {
    // Pattern with generics and optional TypeScript name
    (
        $(#[$attr:meta])*
        $vis:vis struct $ident:ident<$($generic:ident),+ $(,)?> ( $ty:ty ) $(as $ts_name:literal)?
    ) => {
        $(#[$attr])*
        $vis struct $ident<$($generic),+>($ty);

        impl<$($generic: specta::Type),+> specta::Type for $ident<$($generic),+> {
            fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
                $crate::branded!(@define types, $ident, $ty, $crate::branded!(@brand $ident $( $ts_name )?), [$($generic),+])
            }
        }
    };

    // Pattern without generics
    (
        $(#[$attr:meta])*
        $vis:vis struct $ident:ident ( $ty:ty ) $(as $ts_name:literal)?
    ) => {
        $(#[$attr])*
        $vis struct $ident($ty);

        impl specta::Type for $ident {
            fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
                $crate::branded!(@define types, $ident, $ty, $crate::branded!(@brand $ident $( $ts_name )?), [])
            }
        }
    };

    // Registers the branded type as a container-inline named declaration, the
    // way `#[specta(inline)]` does: every use site expands to the payload
    // (`NamedReferenceType::Inline`), formats see and rewrite it like any other
    // datatype, and nothing is exported on its own. The declaration records the
    // brand, which the TypeScript exporter renders as `<payload> & { ... }`.
    (@define $types:ident, $ident:ident, $ty:ty, $brand:expr, [$($generic:ident),*]) => {{
        // One marker per `impl`, so two branded types never share a
        // declaration, even when one `macro_rules!` expands both.
        #[allow(dead_code, non_camel_case_types)]
        struct __SpectaMarker;

        fn __attributes(
            _: &mut specta::Types,
            attributes: &mut specta::datatype::Attributes,
        ) {
            attributes.insert(
                $crate::BRAND_ATTRIBUTE,
                ::std::string::String::from($brand),
            );
        }

        static __SPECTA_GENERICS: &[specta::datatype::GenericDefinition] = &[$(
            specta::datatype::GenericDefinition::new(
                ::std::borrow::Cow::Borrowed(stringify!($generic)),
                ::core::option::Option::None,
            ),
        )*];

        $types.define_instantiation_params(
            ::core::any::TypeId::of::<__SpectaMarker>(),
            concat!(module_path!(), "::", stringify!($ident)),
            ::core::option::Option::None,
            stringify!($ident),
            module_path!(),
            __SPECTA_GENERICS,
            "",
            ::core::option::Option::None,
            ::core::option::Option::Some(__attributes),
            &[$(specta::InstantiationParam::Resolved {
                name: stringify!($generic),
                identity: ::std::any::type_name::<$generic>(),
                definition: <$generic as specta::Type>::definition,
            }),*],
            &[$(::std::any::type_name::<$generic>()),*],
            false,
            true,
            false,
            specta::Types::define::<$ty>,
            specta::Types::define::<$ty>,
        )
    }};

    // Internal
     (@brand $ident:ident $ts_name:literal) => {
         $ts_name
     };
     (@brand $ident:ident) => {
         stringify!($ident)
     };
}

/// The declaration attribute that marks a [`branded!`](crate::branded) type,
/// holding its brand as a `String`.
///
/// The TypeScript exporter renders an inline reference to a declaration with
/// this attribute as `<payload> & { readonly __brand: "<brand>" }`. Other
/// exporters ignore it and render the payload.
#[doc(hidden)]
pub const BRAND_ATTRIBUTE: &str = "specta_typescript:brand";

/// Runtime payload for a TypeScript branded type.
///
/// [`branded!`](crate::branded) does not store a `Branded`: it registers an
/// inline declaration whose payload formats such as `specta_serde::Format` and
/// `specta_serde::PhasesFormat` see and rewrite like any other datatype. The
/// exporter builds a `Branded` from it when rendering, which is the value the
/// [`Typescript::branded_type_impl`](crate::Typescript::branded_type_impl)
/// callback receives.
///
/// A `Branded` can also be stored by hand with
/// `Reference::opaque(Branded::new(..))`. That still renders, but its payload
/// is opaque to formats: none of them rewrite it, so prefer `branded!` for
/// payloads a format changes, such as types with Serde attributes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Branded {
    brand: Cow<'static, str>,
    ty: DataType,
}

impl Branded {
    /// Construct a branded type from a brand label and inner type.
    pub fn new(brand: impl Into<Cow<'static, str>>, ty: DataType) -> Self {
        Self {
            brand: brand.into(),
            ty,
        }
    }

    /// Get the brand label.
    pub fn brand(&self) -> &Cow<'static, str> {
        &self.brand
    }

    /// Get the inner data type.
    pub fn ty(&self) -> &DataType {
        &self.ty
    }
}

/// Brand labels for a graph, keyed by the declaration each use site points at.
///
/// Building this once lets a graph be lowered while it is mutated, without
/// cloning the graph just to look its own declarations up.
pub(crate) type Brands = HashMap<NamedReference, Cow<'static, str>>;

/// Collects the brand of every [`branded!`](crate::branded) declaration in
/// `types`.
///
/// The map is empty when the graph has no branded declarations.
pub(crate) fn collect_brands(types: &Types) -> Brands {
    types
        .iter_references()
        .filter_map(|(reference, ndt)| {
            ndt.attributes
                .get_as::<String>(BRAND_ATTRIBUTE)
                .map(|brand| (reference, brand.clone().into()))
        })
        .collect()
}

/// Where [`lower`] finds the brand of a use-site reference.
trait BrandSource {
    fn brand(&self, reference: &NamedReference) -> Option<&str>;
}

impl BrandSource for Types {
    fn brand(&self, reference: &NamedReference) -> Option<&str> {
        self.get(reference)
            .and_then(|ndt| ndt.attributes.get_as::<String>(BRAND_ATTRIBUTE))
            .map(String::as_str)
    }
}

impl BrandSource for Brands {
    fn brand(&self, reference: &NamedReference) -> Option<&str> {
        // References compare their use site as well as the declaration, so
        // strip the use site to get the declaration's key.
        self.get(&reference.with_generics(Vec::new()))
            .map(Cow::as_ref)
    }
}

/// Rewrites each inline reference to a [`branded!`](crate::branded) type in
/// `dt` into the [`Branded`] value the renderer draws.
///
/// `branded!` registers a container-inline declaration so formats see the
/// payload like any other datatype. Rendering, the
/// [`Typescript::branded_type_impl`](crate::Typescript::branded_type_impl)
/// callback and the precedence rules all work on [`Branded`], so the exporter
/// lowers to it once, after formatting, instead of checking the declaration at
/// every place that renders an inline reference.
fn lower(brands: &impl BrandSource, dt: &mut DataType) {
    let fields = |fields: &mut Fields| match fields {
        Fields::Unit => {}
        Fields::Unnamed(unnamed) => unnamed
            .fields
            .iter_mut()
            .filter_map(|field| field.ty.as_mut())
            .for_each(|ty| lower(brands, ty)),
        Fields::Named(named) => named
            .fields
            .iter_mut()
            .filter_map(|(_, field)| field.ty.as_mut())
            .for_each(|ty| lower(brands, ty)),
    };

    match dt {
        DataType::Primitive(_) | DataType::Generic(_) => {}
        DataType::List(list) => lower(brands, &mut list.ty),
        DataType::Map(map) => {
            lower(brands, map.key_ty_mut());
            lower(brands, map.value_ty_mut());
        }
        DataType::Nullable(inner) => lower(brands, inner),
        DataType::Tuple(tuple) => tuple.elements.iter_mut().for_each(|ty| lower(brands, ty)),
        DataType::Intersection(parts) => parts.iter_mut().for_each(|ty| lower(brands, ty)),
        DataType::Struct(strct) => fields(&mut strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter_mut()
            .for_each(|(_, variant)| fields(&mut variant.fields)),
        DataType::Reference(Reference::Named(reference)) => {
            match &mut reference.inner {
                NamedReferenceType::Inline { dt: payload, .. } => lower(brands, payload),
                NamedReferenceType::Reference { generics, .. } => {
                    generics.iter_mut().for_each(|(_, ty)| lower(brands, ty))
                }
                NamedReferenceType::Recursive(_) => {}
            }

            if let NamedReferenceType::Inline { dt: payload, .. } = &reference.inner
                && let Some(brand) = brands.brand(reference)
            {
                *dt = Reference::opaque(Branded::new(brand.to_owned(), (**payload).clone())).into();
            }
        }
        // A `Branded` built by hand may hold a `branded!` type in its payload.
        DataType::Reference(Reference::Opaque(opaque)) => {
            if let Some(branded) = opaque.downcast_ref::<Branded>() {
                let mut payload = branded.ty.clone();
                lower(brands, &mut payload);
                if payload != branded.ty {
                    *dt = Reference::opaque(Branded::new(branded.brand.clone(), payload)).into();
                }
            }
        }
    }
}

/// Whether [`lower`] would change anything in `dt`.
///
/// This mirrors [`lower`] without mutating, so a caller can borrow an
/// already-lowered datatype instead of cloning and re-lowering it.
fn contains_brand(brands: &impl BrandSource, dt: &DataType) -> bool {
    let fields = |fields: &Fields| match fields {
        Fields::Unit => false,
        Fields::Unnamed(unnamed) => unnamed
            .fields
            .iter()
            .filter_map(|field| field.ty.as_ref())
            .any(|ty| contains_brand(brands, ty)),
        Fields::Named(named) => named
            .fields
            .iter()
            .filter_map(|(_, field)| field.ty.as_ref())
            .any(|ty| contains_brand(brands, ty)),
    };

    match dt {
        DataType::Primitive(_) | DataType::Generic(_) => false,
        DataType::List(list) => contains_brand(brands, &list.ty),
        DataType::Map(map) => {
            contains_brand(brands, map.key_ty()) || contains_brand(brands, map.value_ty())
        }
        DataType::Nullable(inner) => contains_brand(brands, inner),
        DataType::Tuple(tuple) => tuple.elements.iter().any(|ty| contains_brand(brands, ty)),
        DataType::Intersection(parts) => parts.iter().any(|ty| contains_brand(brands, ty)),
        DataType::Struct(strct) => fields(&strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter()
            .any(|(_, variant)| fields(&variant.fields)),
        DataType::Reference(Reference::Named(reference)) => {
            let nested = match &reference.inner {
                NamedReferenceType::Inline { dt: payload, .. } => contains_brand(brands, payload),
                NamedReferenceType::Reference { generics, .. } => {
                    generics.iter().any(|(_, ty)| contains_brand(brands, ty))
                }
                NamedReferenceType::Recursive(_) => false,
            };
            nested
                || (matches!(reference.inner, NamedReferenceType::Inline { .. })
                    && brands.brand(reference).is_some())
        }
        DataType::Reference(Reference::Opaque(opaque)) => opaque
            .downcast_ref::<Branded>()
            .is_some_and(|branded| contains_brand(brands, &branded.ty)),
    }
}

fn declaration_contains_brand(brands: &impl BrandSource, ndt: &NamedDataType) -> bool {
    ndt.generics
        .iter()
        .filter_map(|generic| generic.default.as_ref())
        .any(|default| contains_brand(brands, default))
        || ndt.ty.as_ref().is_some_and(|ty| contains_brand(brands, ty))
}

/// [`lower`] for a datatype rendered against `types`, borrowing it unchanged
/// when it contains nothing left to lower.
pub(crate) fn lowered<'a>(types: &Types, dt: Cow<'a, DataType>) -> Cow<'a, DataType> {
    if !contains_brand(types, &dt) {
        return dt;
    }
    let mut dt = dt.into_owned();
    lower(types, &mut dt);
    Cow::Owned(dt)
}

/// [`lower`] for a declaration, borrowing it unchanged when it contains
/// nothing left to lower.
pub(crate) fn lowered_declaration<'a>(
    brands: &Brands,
    ndt: &'a NamedDataType,
) -> Cow<'a, NamedDataType> {
    if !declaration_contains_brand(brands, ndt) {
        return Cow::Borrowed(ndt);
    }
    let mut ndt = ndt.clone();
    lower_declaration(brands, &mut ndt);
    Cow::Owned(ndt)
}

/// [`lower`] for a declaration.
fn lower_declaration(brands: &impl BrandSource, ndt: &mut NamedDataType) {
    for generic in ndt.generics.to_mut() {
        if let Some(default) = &mut generic.default {
            lower(brands, default);
        }
    }
    if let Some(ty) = &mut ndt.ty {
        lower(brands, ty);
    }
}

/// [`lower`] for every declaration and root of a formatted graph.
pub(crate) fn lower_types(types: Types) -> Types {
    let brands = collect_brands(&types);
    if brands.is_empty() {
        return types;
    }
    let mut types = types;
    types.for_each_named_mut(|ndt| lower_declaration(&brands, ndt));
    types.map_roots(|mut root| {
        lower(&brands, &mut root);
        root
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    crate::branded!(#[allow(dead_code)] struct TestId(u32) as "testId");

    #[allow(dead_code)]
    #[derive(specta::Type)]
    #[specta(collect = false)]
    struct HasTestId {
        id: TestId,
    }

    fn holder(types: &Types) -> &NamedDataType {
        types
            .iter_unsorted()
            .find(|ndt| ndt.name == "HasTestId")
            .expect("holder declaration")
    }

    /// Lowering is idempotent, so a datatype from an already-lowered graph must
    /// be borrowed rather than cloned and walked again. The branded callback
    /// renders its payload through this path.
    #[test]
    fn already_lowered_datatypes_are_borrowed() {
        let types = lower_types(Types::default().register::<HasTestId>());
        let body = holder(&types).ty.as_ref().expect("holder body");

        let lowered = lowered(&types, Cow::Borrowed(body));

        assert!(matches!(lowered, Cow::Borrowed(_)));
    }

    /// `primitives::export` lowers supplied declarations. It must borrow them
    /// when the graph is already lowered, which keeps the declaration address
    /// stable for the alias-cycle pointer check.
    #[test]
    fn lowered_declarations_borrow_already_lowered_graphs() {
        let raw = Types::default().register::<HasTestId>();
        let brands = collect_brands(&raw);
        assert!(!brands.is_empty(), "the graph declares a branded type");
        assert!(matches!(
            lowered_declaration(&brands, holder(&raw)),
            Cow::Owned(_)
        ));

        let types = lower_types(raw);
        assert!(matches!(
            lowered_declaration(&brands, holder(&types)),
            Cow::Borrowed(_)
        ));
    }
}
