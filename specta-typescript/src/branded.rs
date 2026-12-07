use std::borrow::Cow;

use specta::{
    Types,
    datatype::{DataType, Fields, NamedDataType, NamedReferenceType, Reference},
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

/// Whether any declaration in `types` is a [`branded!`](crate::branded) type.
pub(crate) fn has_brands(types: &Types) -> bool {
    types
        .iter_unsorted()
        .any(|ndt| ndt.attributes.contains_key(BRAND_ATTRIBUTE))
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
fn lower(types: &Types, dt: &mut DataType) {
    let fields = |fields: &mut Fields| match fields {
        Fields::Unit => {}
        Fields::Unnamed(unnamed) => unnamed
            .fields
            .iter_mut()
            .filter_map(|field| field.ty.as_mut())
            .for_each(|ty| lower(types, ty)),
        Fields::Named(named) => named
            .fields
            .iter_mut()
            .filter_map(|(_, field)| field.ty.as_mut())
            .for_each(|ty| lower(types, ty)),
    };

    match dt {
        DataType::Primitive(_) | DataType::Generic(_) => {}
        DataType::List(list) => lower(types, &mut list.ty),
        DataType::Map(map) => {
            lower(types, map.key_ty_mut());
            lower(types, map.value_ty_mut());
        }
        DataType::Nullable(inner) => lower(types, inner),
        DataType::Tuple(tuple) => tuple.elements.iter_mut().for_each(|ty| lower(types, ty)),
        DataType::Intersection(parts) => parts.iter_mut().for_each(|ty| lower(types, ty)),
        DataType::Struct(strct) => fields(&mut strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter_mut()
            .for_each(|(_, variant)| fields(&mut variant.fields)),
        DataType::Reference(Reference::Named(reference)) => {
            match &mut reference.inner {
                NamedReferenceType::Inline { dt: payload, .. } => lower(types, payload),
                NamedReferenceType::Reference { generics, .. } => {
                    generics.iter_mut().for_each(|(_, ty)| lower(types, ty))
                }
                NamedReferenceType::Recursive(_) => {}
            }

            if let NamedReferenceType::Inline { dt: payload, .. } = &reference.inner
                && let Some(brand) = types
                    .get(reference)
                    .and_then(|ndt| ndt.attributes.get_as::<String>(BRAND_ATTRIBUTE))
            {
                *dt = Reference::opaque(Branded::new(brand.clone(), (**payload).clone())).into();
            }
        }
        // A `Branded` built by hand may hold a `branded!` type in its payload.
        DataType::Reference(Reference::Opaque(opaque)) => {
            if let Some(branded) = opaque.downcast_ref::<Branded>() {
                let mut payload = branded.ty.clone();
                lower(types, &mut payload);
                if payload != branded.ty {
                    *dt = Reference::opaque(Branded::new(branded.brand.clone(), payload)).into();
                }
            }
        }
    }
}

/// [`lower`] for a datatype rendered against `types`, borrowing it unchanged
/// when `types` has no branded declaration.
pub(crate) fn lowered<'a>(types: &Types, dt: Cow<'a, DataType>) -> Cow<'a, DataType> {
    if !has_brands(types) {
        return dt;
    }
    let mut dt = dt.into_owned();
    lower(types, &mut dt);
    Cow::Owned(dt)
}

/// [`lower`] for a declaration rendered against `types`.
pub(crate) fn lower_declaration(types: &Types, ndt: &mut NamedDataType) {
    for generic in ndt.generics.to_mut() {
        if let Some(default) = &mut generic.default {
            lower(types, default);
        }
    }
    if let Some(ty) = &mut ndt.ty {
        lower(types, ty);
    }
}

/// [`lower`] for every declaration and root of a formatted graph.
pub(crate) fn lower_types(types: Types) -> Types {
    if !has_brands(&types) {
        return types;
    }
    let source = types.clone();
    let mut types = types;
    types.for_each_named_mut(|ndt| lower_declaration(&source, ndt));
    types.map_roots(|mut root| {
        lower(&source, &mut root);
        root
    })
}
