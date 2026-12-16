//! Hidden runtime builders called by `#[derive(Type)]`.
//!
//! Derived implementations describe their shape with `Copy` static tables
//! instead of emitting imperative builder code per field and variant. Rust
//! const-promotes those tables into read-only data, so every derived type
//! compiles to a single call into the non-generic builders here rather than
//! monomorphising builder chains, drop flags, and cleanup paths per field.

#![allow(missing_docs)]

use std::{borrow::Cow, panic::Location, sync::atomic::AtomicU8};

use crate::{
    Type, Types,
    datatype::{
        self, Attributes, DataType, Deprecated, Enum, Field, Fields, Generic, GenericDefinition,
        NamedDataType, NamedFields, NamedId, NamedReference, NamedReferenceType, Reference, Struct,
        UnnamedFields, Variant,
    },
    types::GenericSubstitutionSlot,
};

/// Process-unique static marker whose address identifies one `impl Type` block.
///
/// Storing a 1-byte [`AtomicU8`] guarantees a non-zero-sized, interior-mutable
/// global that LLVM and linkers cannot merge across distinct `static` items
/// (even under fat LTO / ICF), eliminating per-derive marker structs and
/// `TypeId::of` monomorphisations. Also carries `module_path` and `name` so
/// diagnostic paths (`module_path::name`) require neither `concat!` macro
/// expansions nor extra call arguments.
pub struct Id {
    #[allow(dead_code)]
    pin: AtomicU8,
    pub(crate) module_path: &'static str,
    pub(crate) name: &'static str,
}

impl Id {
    pub const fn new(module_path: &'static str, name: &'static str) -> Self {
        Self {
            pin: AtomicU8::new(0),
            module_path,
            name,
        }
    }

    #[inline]
    pub(crate) fn addr(&'static self) -> usize {
        std::ptr::from_ref(self).addr()
    }

    pub(crate) fn display(&self) -> Cow<'static, str> {
        if self.module_path.is_empty() {
            Cow::Borrowed(self.name)
        } else {
            Cow::Owned(format!("{}::{}", self.module_path, self.name))
        }
    }

    pub(crate) fn fmt_debug(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.module_path.is_empty() {
            write!(f, "i:{}", self.name)
        } else {
            write!(f, "i:{}::{}", self.module_path, self.name)
        }
    }
}

/// Function pointer that resolves a type to its [`DataType`].
pub type ResolveFn = fn(&mut Types) -> DataType;

/// Function pointer returning a type's [`std::any::type_name`].
///
/// Storing the function pointer rather than calling `type_name::<T>()` inline
/// lets rustc const-promote every descriptor array into read-only `.data.rel.ro`,
/// even on stable toolchains where `const_type_name` is not yet stabilized.
pub type TypeNameFn = fn() -> &'static str;

/// Static deprecation payload: `(since, note)`.
///
/// Bare `#[deprecated]` uses `(None, "")`, matching the legacy `Deprecated::with_since_note`
/// encoding emitted by the derive.
pub type DepSpec = (Option<&'static str>, &'static str);

/// Plain named struct/variant field: `(name, resolve_fn, flags)`.
pub type PlainNamedField = (&'static str, ResolveFn, u8);

/// Plain unnamed struct/variant field: `(resolve_fn, flags)`.
pub type PlainUnnamedField = (ResolveFn, u8);

/// Field was declared as `Option<T>` (`specta:nullable`).
pub const FIELD_NULLABLE: u8 = 1 << 0;
/// Field was marked optional (`#[specta(optional)]` / `#[specta(default)]`).
pub const FIELD_OPTIONAL: u8 = 1 << 1;
/// Field type should be resolved inline (`#[specta(inline)]`).
pub const FIELD_INLINE: u8 = 1 << 2;
/// Field type was overridden (`#[specta(type = ...)]` -> `specta:type_override`).
pub const FIELD_TYPE_OVERRIDE: u8 = 1 << 3;
/// Field is skipped (`Field::ty = None`); its resolver is never called.
pub const FIELD_SKIP: u8 = 1 << 4;
/// Field mentions no enclosing generic parameter and must run in an empty substitution scope.
pub const FIELD_ISOLATE: u8 = 1 << 5;

/// Variant is skipped (`Variant::skip = true`).
pub const VARIANT_SKIP: u8 = 1 << 0;
/// Variant payload was overridden (`#[specta(type = ...)]` -> `specta:type_override`).
pub const VARIANT_TYPE_OVERRIDE: u8 = 1 << 1;

/// Container declares at least one const generic parameter.
pub const GENERIC_HAS_CONST_PARAM: u8 = 1 << 0;
/// Container is marked `#[specta(inline)]`.
pub const GENERIC_INLINE: u8 = 1 << 1;
/// Container has no used type parameters and isolates its entire body in one empty scope.
pub const GENERIC_ISOLATE_BODY: u8 = 1 << 2;

/// Shared generic-parameter placeholder whose name (1..=16 UTF-8 bytes) is packed
/// little-endian into `N`.
///
/// Sharing one placeholder type across the entire crate removes per-derive
/// `struct __P0; impl Type for __P0` boilerplate and deduplicates container
/// instantiations such as `Vec<PH<84>>` / `Option<PH<84>>` across every generic
/// type declaring `<T>`.
pub struct PH<const N: u128>;

const ASCII_CHARS: &str = "\
\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x0f\
\x10\x11\x12\x13\x14\x15\x16\x17\x18\x19\x1a\x1b\x1c\x1d\x1e\x1f\
\x20!\"#$%&'()*+,-./0123456789:;<=>?\
@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_\
`abcdefghijklmnopqrstuvwxyz{|}~\x7f";

const _: () = {
    assert!(ASCII_CHARS.len() == 128);
    assert!(ASCII_CHARS.as_bytes()[b'A' as usize] == b'A');
    assert!(ASCII_CHARS.as_bytes()[b'T' as usize] == b'T');
    assert!(ASCII_CHARS.as_bytes()[b'z' as usize] == b'z');
};

fn decode_placeholder_name(packed: u128) -> Cow<'static, str> {
    if packed < 128 {
        let idx = packed as usize;
        return Cow::Borrowed(&ASCII_CHARS[idx..idx + 1]);
    }

    let bytes = packed.to_le_bytes();
    let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let name = String::from_utf8(bytes[..len].to_vec())
        .expect("packed generic parameter name is valid UTF-8");
    Cow::Owned(name)
}

impl<const N: u128> Type for PH<N> {
    fn definition(_: &mut Types) -> DataType {
        DataType::Generic(Generic::new(decode_placeholder_name(N)))
    }
}

/// Placeholder resolver for skipped fields. Never invoked because `FIELD_SKIP` is set.
pub fn skip(_: &mut Types) -> DataType {
    unreachable!("skipped field type is never resolved")
}

/// Builds a `DataType::Generic` for a fallback placeholder type (`name.len() > 16`).
pub fn generic(name: &'static str) -> DataType {
    DataType::Generic(Generic::new(Cow::Borrowed(name)))
}

/// Const constructor for a plain [`GenericDefinition`] with no default.
pub const fn gd(name: &'static str) -> GenericDefinition {
    GenericDefinition::new(Cow::Borrowed(name), None)
}

/// Static generic-substitution slot descriptor.
#[derive(Copy, Clone)]
pub enum SL<'a> {
    /// Enclosing parameter slot: `(std::any::type_name::<T>, "T")`.
    G(TypeNameFn, &'static str),
    /// Nested compound argument slots.
    N(&'a [SL<'a>]),
    /// Concrete argument to step over.
    S,
}

/// Flat static bytecode instruction describing a derived container, its variants,
/// fields, docs, deprecation, and format-agnostic runtime attributes.
///
/// Using a single flat `&[Op<'_>]` slice instead of deeply nested slices reduces
/// rustc promoted MIR bodies from O(fields + variants) to 1 per derive, cutting
/// `type_check_crate`, `MIR_borrow_checking`, and emitted token volume.
#[derive(Copy, Clone)]
pub enum Op<'a> {
    /// Shared identity `(key, version)`. Must appear before the body header when present.
    Key(&'static str, u32),
    /// Unit struct body (`Struct::unit()`). Switches target to `Container`.
    SU,
    /// Named struct body. Switches target to `Container`.
    SN,
    /// Unnamed (tuple / newtype / transparent) struct body. Switches target to `Container`.
    SG,
    /// Enum body. Switches target to `Container`.
    E,
    /// `#[specta(type = T)]` container override: `(resolve_fn, flags)`.
    O(ResolveFn, u8),
    /// `#[specta(type = T)]` container override in declaration: `(type_name_fn, resolve_fn, slots)`.
    OD(TypeNameFn, ResolveFn, &'a [SL<'a>]),
    /// Switches attribute target back to `Container` (used after fields/variants for
    /// container-level type-resolving attributes such as conversion targets).
    C,
    /// Unit enum variant: `(name, flags)`. Switches target to `Variant`.
    V(&'static str, u8),
    /// Unnamed enum variant: `(name, flags)`. Switches target to `Variant`.
    VU(&'static str, u8),
    /// Named enum variant: `(name, flags)`. Switches target to `Variant`.
    VN(&'static str, u8),
    /// Named field: `(name, resolve_fn, flags)`. Switches target to `Field`.
    F(&'static str, ResolveFn, u8),
    /// Unnamed field: `(resolve_fn, flags)`. Switches target to `Field`.
    U(ResolveFn, u8),
    /// Declaration field resolved via `define_root`: `(name, type_name_fn, resolve_fn, flags, slots)`.
    FD(&'static str, TypeNameFn, ResolveFn, u8, &'a [SL<'a>]),
    /// Documentation string for the current target (variant or field).
    Doc(&'static str),
    /// Deprecation metadata `(since, note)` for the current target (decl, variant, or field).
    Dep(Option<&'static str>, &'static str),
    /// Boolean `true` attribute on the current target.
    AB(&'static str),
    /// Owned `String` attribute on the current target.
    AS(&'static str, &'static str),
    /// Two keys sharing the same owned `String` value on the current target.
    AS2(&'static str, &'static str, &'static str),
    /// `Vec<String>` attribute on the current target.
    AL(&'static str, &'static [&'static str]),
    /// Resolved `DataType` attribute on the current target.
    AT(&'static str, ResolveFn),
    /// Resolved `DataType` attribute isolated in an empty substitution scope.
    ATI(&'static str, ResolveFn),
    /// Resolved `DataType` attribute via `define_root`.
    ATR(&'static str, TypeNameFn, ResolveFn),
    /// Resolved `DataType` attribute via `define_root` with substitution slots.
    ATS(&'static str, TypeNameFn, ResolveFn, &'a [SL<'a>]),
}

/// Container body descriptor passed by generic / const / inline derives.
#[derive(Copy, Clone)]
pub enum Body<'a> {
    /// Plain named struct (no container/field metadata).
    NP(&'a [PlainNamedField]),
    /// Plain unnamed struct (no container/field metadata).
    UP(&'a [PlainUnnamedField]),
    /// General bytecode stream (enums, rich/annotated structs, overrides, declarations).
    Ops(&'a [Op<'a>]),
}

/// Compact generic instantiation parameter descriptor.
#[derive(Copy, Clone)]
pub enum P {
    /// Resolved parameter: `(name, std::any::type_name::<T>, <T as Type>::definition)`.
    R(&'static str, TypeNameFn, ResolveFn),
    /// Unused/skipped parameter.
    S,
}

/// Compact parameter descriptor for built-in `impl_ndt!` implementations.
#[derive(Copy, Clone)]
pub(crate) enum BuiltinParam {
    Resolved(&'static str, TypeNameFn, ResolveFn),
    Generic(&'static str, TypeNameFn),
}

/// Generic parameter default descriptor (only for containers with generic defaults).
#[derive(Copy, Clone)]
pub enum GD<'a> {
    /// Parameter without a default.
    P(&'static str),
    /// Parameter with a plain/isolated default.
    D(&'static str, ResolveFn, u8),
    /// Parameter with a `define_root` default (with optional substitution slots).
    DR(&'static str, TypeNameFn, ResolveFn, &'a [SL<'a>]),
}

/// Static metadata shared across all instantiations of a generic / const / inline container.
///
/// Embeds [`Id`] (which carries `module_path` and `name`) so `&GM` serves as both
/// the declaration metadata and its unique static identity without an extra marker
/// item. Kept as a tuple struct rather than a `const fn` constructor so
/// `&[GenericDefinition]` arguments stay in static lifetime promotion without
/// triggering `E0493`.
pub struct GM<'a>(
    pub Id,
    pub Option<(&'static str, u32)>,
    pub &'static str,
    pub Option<DepSpec>,
    pub &'a [Op<'a>],
    pub &'static [GenericDefinition],
    pub u8,
);

fn dep_from_spec((since, note): DepSpec) -> Deprecated {
    Deprecated::with_since_note(since.map(Cow::Borrowed), Cow::Borrowed(note))
}

fn convert_slots(slots: &[SL<'_>]) -> Vec<GenericSubstitutionSlot> {
    slots
        .iter()
        .map(|slot| match *slot {
            SL::G(type_name, generic) => GenericSubstitutionSlot::Generic {
                name: type_name(),
                generic: Generic::new(Cow::Borrowed(generic)),
            },
            SL::N(nested) => GenericSubstitutionSlot::Nested(convert_slots(nested)),
            SL::S => GenericSubstitutionSlot::Skip,
        })
        .collect()
}

fn resolve_plain_ty(types: &mut Types, resolve: ResolveFn, flags: u8) -> Option<DataType> {
    if flags & FIELD_SKIP != 0 {
        return None;
    }

    let dt = if flags & FIELD_INLINE != 0 {
        if flags & FIELD_ISOLATE != 0 {
            datatype::inline(types, |types| types.with_generic_substitution(&[], resolve))
        } else {
            datatype::inline(types, resolve)
        }
    } else if flags & FIELD_ISOLATE != 0 {
        types.with_generic_substitution(&[], resolve)
    } else {
        resolve(types)
    };

    Some(dt)
}

fn resolve_decl_ty(
    types: &mut Types,
    type_name: TypeNameFn,
    resolve: ResolveFn,
    flags: u8,
    slots: &[SL<'_>],
) -> Option<DataType> {
    if flags & FIELD_SKIP != 0 {
        return None;
    }

    let name = type_name();
    let dt = if flags & FIELD_INLINE != 0 {
        datatype::inline(types, |types| {
            if slots.is_empty() {
                types.define_root_with(name, resolve)
            } else {
                let converted = convert_slots(slots);
                types.with_generic_substitution(&converted, |types| {
                    types.define_root_with(name, resolve)
                })
            }
        })
    } else if slots.is_empty() {
        types.define_root_with(name, resolve)
    } else {
        let converted = convert_slots(slots);
        types.with_generic_substitution(&converted, |types| types.define_root_with(name, resolve))
    };

    Some(dt)
}

fn apply_attr_op(types: &mut Types, target: &mut Attributes, op: &Op<'_>) {
    match *op {
        Op::AB(key) => target.insert_bool(key, true),
        Op::AS(key, value) => target.insert(key, value.to_owned()),
        Op::AS2(key1, key2, value) => {
            target.insert(key1, value.to_owned());
            target.insert(key2, value.to_owned());
        }
        Op::AL(key, values) => {
            let owned: Vec<String> = values.iter().map(|&v| v.to_owned()).collect();
            target.insert(key, owned);
        }
        Op::AT(key, resolve) => {
            let dt = resolve(types);
            target.insert(key, dt);
        }
        Op::ATI(key, resolve) => {
            let dt = types.with_generic_substitution(&[], resolve);
            target.insert(key, dt);
        }
        Op::ATR(key, type_name, resolve) => {
            let dt = types.define_root_with(type_name(), resolve);
            target.insert(key, dt);
        }
        Op::ATS(key, type_name, resolve, slots) => {
            let converted = convert_slots(slots);
            let dt = types.with_generic_substitution(&converted, |types| {
                types.define_root_with(type_name(), resolve)
            });
            target.insert(key, dt);
        }
        _ => unreachable!("non-attribute op passed to apply_attr_op"),
    }
}

fn build_field_with_ty(ty: Option<DataType>, flags: u8) -> Field {
    let mut attributes = Attributes::default();
    if flags & FIELD_TYPE_OVERRIDE != 0 {
        attributes.insert_bool("specta:type_override", true);
    }
    if flags & FIELD_NULLABLE != 0 {
        attributes.insert_bool("specta:nullable", true);
    }

    Field {
        optional: flags & FIELD_OPTIONAL != 0,
        deprecated: None,
        docs: Cow::Borrowed(""),
        attributes,
        ty,
    }
}

fn build_plain_field(types: &mut Types, resolve: ResolveFn, flags: u8) -> Field {
    let ty = resolve_plain_ty(types, resolve, flags);
    build_field_with_ty(ty, flags)
}

fn build_named_plain_fields(types: &mut Types, fields: &[PlainNamedField]) -> NamedFields {
    let mut out = Vec::with_capacity(fields.len());
    for &(name, resolve, flags) in fields {
        out.push((
            Cow::Borrowed(name),
            build_plain_field(types, resolve, flags),
        ));
    }
    NamedFields { fields: out }
}

fn build_unnamed_plain_fields(types: &mut Types, fields: &[PlainUnnamedField]) -> UnnamedFields {
    let mut out = Vec::with_capacity(fields.len());
    for &(resolve, flags) in fields {
        out.push(build_plain_field(types, resolve, flags));
    }
    UnnamedFields { fields: out }
}

fn is_body_header(op: &Op<'_>) -> bool {
    matches!(
        op,
        Op::SU | Op::SN | Op::SG | Op::E | Op::O(_, _) | Op::OD(_, _, _)
    )
}

/// Splits an `Op` stream into `(decl_prefix_ops, body_ops)` and extracts any
/// leading `Op::Key`.
fn split_decl_prefix<'a>(
    ops: &'a [Op<'a>],
) -> (Option<(&'static str, u32)>, &'a [Op<'a>], &'a [Op<'a>]) {
    let mut key = None;
    let mut body_start = 0;
    for (i, op) in ops.iter().enumerate() {
        if is_body_header(op) {
            body_start = i;
            break;
        }
        if let Op::Key(k, v) = *op {
            key = Some((k, v));
        }
    }
    (key, &ops[..body_start], &ops[body_start..])
}

fn apply_decl_ops(types: &mut Types, ndt: &mut NamedDataType, decl_ops: &[Op<'_>]) {
    for op in decl_ops {
        match *op {
            Op::Key(_, _) => {}
            Op::Dep(since, note) => ndt.deprecated = Some(dep_from_spec((since, note))),
            _ => apply_attr_op(types, &mut ndt.attributes, op),
        }
    }
}

#[derive(Copy, Clone)]
enum Target {
    Container,
    Variant,
    Field,
}

enum ContainerBuilder {
    Struct(Struct),
    Enum(Enum),
}

impl ContainerBuilder {
    fn current_field_mut(&mut self) -> &mut Field {
        let fields = match self {
            Self::Struct(s) => &mut s.fields,
            Self::Enum(e) => {
                &mut e
                    .variants
                    .last_mut()
                    .expect("field op requires active variant")
                    .1
                    .fields
            }
        };
        match fields {
            Fields::Named(n) => &mut n.fields.last_mut().expect("active named field").1,
            Fields::Unnamed(u) => u.fields.last_mut().expect("active unnamed field"),
            Fields::Unit => unreachable!("field op inside unit fields"),
        }
    }

    fn current_variant_mut(&mut self) -> &mut Variant {
        match self {
            Self::Enum(e) => &mut e.variants.last_mut().expect("active variant").1,
            Self::Struct(_) => unreachable!("variant op inside struct"),
        }
    }

    fn container_attrs_mut(&mut self) -> &mut Attributes {
        match self {
            Self::Struct(s) => &mut s.attributes,
            Self::Enum(e) => &mut e.attributes,
        }
    }

    fn push_named_field(&mut self, name: &'static str, field: Field) {
        let fields = match self {
            Self::Struct(s) => &mut s.fields,
            Self::Enum(e) => &mut e.variants.last_mut().expect("active variant").1.fields,
        };
        match fields {
            Fields::Named(n) => n.fields.push((Cow::Borrowed(name), field)),
            _ => unreachable!("named field op outside named container/variant"),
        }
    }

    fn push_unnamed_field(&mut self, field: Field) {
        let fields = match self {
            Self::Struct(s) => &mut s.fields,
            Self::Enum(e) => &mut e.variants.last_mut().expect("active variant").1.fields,
        };
        match fields {
            Fields::Unnamed(u) => u.fields.push(field),
            _ => unreachable!("unnamed field op outside unnamed container/variant"),
        }
    }

    fn push_decl_field(&mut self, name: &'static str, field: Field) {
        let fields = match self {
            Self::Struct(s) => &mut s.fields,
            Self::Enum(e) => &mut e.variants.last_mut().expect("active variant").1.fields,
        };
        match fields {
            Fields::Named(n) => n.fields.push((Cow::Borrowed(name), field)),
            Fields::Unnamed(u) => u.fields.push(field),
            Fields::Unit => unreachable!("declaration field op inside unit fields"),
        }
    }

    fn push_variant(&mut self, name: &'static str, flags: u8, fields: Fields) {
        let mut attributes = Attributes::default();
        if flags & VARIANT_TYPE_OVERRIDE != 0 {
            attributes.insert_bool("specta:type_override", true);
        }
        let variant = Variant {
            skip: flags & VARIANT_SKIP != 0,
            docs: Cow::Borrowed(""),
            deprecated: None,
            fields,
            attributes,
        };
        match self {
            Self::Enum(e) => e.variants.push((Cow::Borrowed(name), variant)),
            Self::Struct(_) => unreachable!("variant op inside struct"),
        }
    }

    fn into_datatype(self) -> DataType {
        match self {
            Self::Struct(s) => DataType::Struct(s),
            Self::Enum(e) => DataType::Enum(e),
        }
    }
}

fn build_ops(types: &mut Types, body_ops: &[Op<'_>]) -> DataType {
    let Some((header, rest)) = body_ops.split_first() else {
        unreachable!("body_ops must start with a body header op");
    };

    let mut builder = match *header {
        Op::SU => ContainerBuilder::Struct(Struct::unit()),
        Op::SN => ContainerBuilder::Struct(Struct {
            fields: Fields::Named(NamedFields { fields: Vec::new() }),
            attributes: Attributes::default(),
        }),
        Op::SG => ContainerBuilder::Struct(Struct {
            fields: Fields::Unnamed(UnnamedFields { fields: Vec::new() }),
            attributes: Attributes::default(),
        }),
        Op::E => ContainerBuilder::Enum(Enum {
            variants: Vec::new(),
            attributes: Attributes::default(),
        }),
        Op::O(resolve, flags) => {
            return datatype::inline(types, |types| {
                if flags & FIELD_ISOLATE != 0 {
                    types.with_generic_substitution(&[], resolve)
                } else {
                    resolve(types)
                }
            });
        }
        Op::OD(type_name, resolve, slots) => {
            return datatype::inline(types, |types| {
                let name = type_name();
                if slots.is_empty() {
                    types.define_root_with(name, resolve)
                } else {
                    let converted = convert_slots(slots);
                    types.with_generic_substitution(&converted, |types| {
                        types.define_root_with(name, resolve)
                    })
                }
            });
        }
        _ => unreachable!("body_ops must start with a body header op"),
    };

    let mut target = Target::Container;
    for op in rest {
        match *op {
            Op::C => target = Target::Container,
            Op::V(name, flags) => {
                builder.push_variant(name, flags, Fields::Unit);
                target = Target::Variant;
            }
            Op::VU(name, flags) => {
                builder.push_variant(
                    name,
                    flags,
                    Fields::Unnamed(UnnamedFields { fields: Vec::new() }),
                );
                target = Target::Variant;
            }
            Op::VN(name, flags) => {
                builder.push_variant(
                    name,
                    flags,
                    Fields::Named(NamedFields { fields: Vec::new() }),
                );
                target = Target::Variant;
            }
            Op::F(name, resolve, flags) => {
                let field = build_plain_field(types, resolve, flags);
                builder.push_named_field(name, field);
                target = Target::Field;
            }
            Op::U(resolve, flags) => {
                let field = build_plain_field(types, resolve, flags);
                builder.push_unnamed_field(field);
                target = Target::Field;
            }
            Op::FD(name, type_name, resolve, flags, slots) => {
                let ty = resolve_decl_ty(types, type_name, resolve, flags, slots);
                let field = build_field_with_ty(ty, flags);
                builder.push_decl_field(name, field);
                target = Target::Field;
            }
            Op::Doc(docs) => match target {
                Target::Variant => builder.current_variant_mut().docs = Cow::Borrowed(docs),
                Target::Field => builder.current_field_mut().docs = Cow::Borrowed(docs),
                Target::Container => unreachable!("container docs are passed directly"),
            },
            Op::Dep(since, note) => {
                let dep = Box::new(dep_from_spec((since, note)));
                match target {
                    Target::Variant => builder.current_variant_mut().deprecated = Some(dep),
                    Target::Field => builder.current_field_mut().deprecated = Some(dep),
                    Target::Container => {
                        unreachable!("container deprecation belongs in decl prefix")
                    }
                }
            }
            _ => {
                let attrs = match target {
                    Target::Container => builder.container_attrs_mut(),
                    Target::Variant => &mut builder.current_variant_mut().attributes,
                    Target::Field => &mut builder.current_field_mut().attributes,
                };
                apply_attr_op(types, attrs, op);
            }
        }
    }

    builder.into_datatype()
}

fn build_body(types: &mut Types, body: &Body<'_>) -> DataType {
    match *body {
        Body::NP(fields) => DataType::Struct(Struct {
            fields: Fields::Named(build_named_plain_fields(types, fields)),
            attributes: Attributes::default(),
        }),
        Body::UP(fields) => DataType::Struct(Struct {
            fields: Fields::Unnamed(build_unnamed_plain_fields(types, fields)),
            attributes: Attributes::default(),
        }),
        Body::Ops(ops) => build_ops(types, ops),
    }
}

fn build_body_maybe_isolated(types: &mut Types, body: &Body<'_>, isolate: bool) -> DataType {
    if isolate {
        types.with_generic_substitution(&[], |types| build_body(types, body))
    } else {
        build_body(types, body)
    }
}

fn collect_identities<'a>(params: &[P], buf: &'a mut [&'static str; 8]) -> Cow<'a, [&'static str]> {
    let mut len = 0;
    let mut overflow: Option<Vec<&'static str>> = None;
    for param in params {
        if let P::R(_, identity_fn, _) = *param {
            let identity = identity_fn();
            if let Some(vec) = &mut overflow {
                vec.push(identity);
            } else if len < buf.len() {
                buf[len] = identity;
                len += 1;
            } else {
                let mut vec = Vec::with_capacity(params.len());
                vec.extend_from_slice(&buf[..len]);
                vec.push(identity);
                overflow = Some(vec);
            }
        }
    }
    match overflow {
        Some(vec) => Cow::Owned(vec),
        None => Cow::Borrowed(&buf[..len]),
    }
}

impl Types {
    #[track_caller]
    fn define_named_with(
        &mut self,
        marker: &'static Id,
        key: Option<(&'static str, u32)>,
        docs: &'static str,
        decl_ops: &[Op<'_>],
        build: &dyn Fn(&mut Types) -> DataType,
    ) -> DataType {
        let (id, version) = NamedId::static_declaration(marker, key);

        if !self.should_inline && self.is_completed(&id, version) {
            return Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Reference {
                    generics: Vec::new(),
                },
            })
            .into();
        }

        let generic_substitution_base = self.generic_substitution_cursor();
        let location = Location::caller().to_owned();

        self.with_generic_substitution(&[], |types| {
            NamedDataType::init(
                id,
                version,
                Vec::new(),
                &[],
                false,
                false,
                generic_substitution_base,
                location,
                types,
                &|types, ndt| {
                    ndt.name = Cow::Borrowed(marker.name);
                    ndt.module_path = Cow::Borrowed(marker.module_path);
                    ndt.docs = Cow::Borrowed(docs);
                    apply_decl_ops(types, ndt, decl_ops);
                    ndt.ty = Some(build(types));
                },
                build,
            )
            .into()
        })
    }

    /// Registers a plain named struct (no key, deprecation, or container/field metadata).
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_named_plain(
        &mut self,
        marker: &'static Id,
        docs: &'static str,
        fields: &[PlainNamedField],
    ) -> DataType {
        self.define_named_with(marker, None, docs, &[], &|types| {
            DataType::Struct(Struct {
                fields: Fields::Named(build_named_plain_fields(types, fields)),
                attributes: Attributes::default(),
            })
        })
    }

    /// Registers a plain unnamed (tuple/newtype/transparent) struct.
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_unnamed_plain(
        &mut self,
        marker: &'static Id,
        docs: &'static str,
        fields: &[PlainUnnamedField],
    ) -> DataType {
        self.define_named_with(marker, None, docs, &[], &|types| {
            DataType::Struct(Struct {
                fields: Fields::Unnamed(build_unnamed_plain_fields(types, fields)),
                attributes: Attributes::default(),
            })
        })
    }

    /// Registers a plain unit struct.
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_unit_plain(&mut self, marker: &'static Id, docs: &'static str) -> DataType {
        self.define_named_with(marker, None, docs, &[], &|_| {
            DataType::Struct(Struct::unit())
        })
    }

    /// Registers any non-generic container described by a flat [`Op`] bytecode slice.
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_ops(
        &mut self,
        marker: &'static Id,
        docs: &'static str,
        ops: &[Op<'_>],
    ) -> DataType {
        let (key, decl_ops, body_ops) = split_decl_prefix(ops);
        self.define_named_with(marker, key, docs, decl_ops, &|types| {
            build_ops(types, body_ops)
        })
    }

    #[track_caller]
    fn define_generic_with(
        &mut self,
        meta: &'static GM<'static>,
        generics: Cow<'static, [GenericDefinition]>,
        params: &[P],
        concrete: &Body<'_>,
        declaration: &Body<'_>,
    ) -> DataType {
        let (id, version) = NamedId::static_declaration(&meta.0, meta.1);
        let has_const_param = meta.6 & GENERIC_HAS_CONST_PARAM != 0;
        let inline = meta.6 & GENERIC_INLINE != 0;
        let isolate = meta.6 & GENERIC_ISOLATE_BODY != 0;

        let mut id_buf = [""; 8];
        let identities = collect_identities(params, &mut id_buf);
        let identities: &[&'static str] = &identities;

        let build_concrete =
            |types: &mut Types| build_body_maybe_isolated(types, concrete, isolate);
        let build_decl = |types: &mut Types| build_body_maybe_isolated(types, declaration, isolate);

        if inline
            && self.generic_substitutions.is_empty()
            && self.is_completed(&id, version)
            && self.is_known_non_recursive(&id, version, identities, false)
            && !self.stack.iter().any(|frame| frame.id == id)
        {
            return self.repeat_inline_expansion(
                id,
                identities,
                true,
                false,
                false,
                true,
                &build_concrete,
            );
        }

        let generic_substitution_base = self.generic_substitution_cursor();
        let mut instantiation_generics = Vec::with_capacity(params.len());
        let mut id_idx = 0;
        for param in params {
            match *param {
                P::R(name, _, definition) => {
                    let identity = identities[id_idx];
                    id_idx += 1;
                    instantiation_generics.push((
                        Generic::new(Cow::Borrowed(name)),
                        self.define_param_with(identity, definition),
                    ));
                }
                P::S => self.skip_param_slot(),
            }
        }

        if !inline && !self.should_inline && self.is_completed(&id, version) {
            // `NamedDataType::init` rewinds the substitution scope to the base
            // before checking the slot and `define_generic_with` restores it to
            // the position the parameters left. A build that does not run still
            // performs both rewinds, clearing the consumed flags in that range,
            // so do the same here.
            let generic_substitution_after = self.generic_substitution_cursor();
            self.set_generic_substitution_cursor(generic_substitution_base);
            self.set_generic_substitution_cursor(generic_substitution_after);

            return Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Reference {
                    generics: instantiation_generics,
                },
            })
            .into();
        }

        let generic_substitution_after = self.generic_substitution_cursor();
        let location = Location::caller().to_owned();

        let run = |types: &mut Types| {
            let build_ndt = |types: &mut Types, ndt: &mut NamedDataType| {
                ndt.name = Cow::Borrowed(meta.0.name);
                ndt.module_path = Cow::Borrowed(meta.0.module_path);
                ndt.generics = generics.clone();
                ndt.docs = Cow::Borrowed(meta.2);
                ndt.deprecated = meta.3.map(dep_from_spec);
                for op in meta.4 {
                    apply_attr_op(types, &mut ndt.attributes, op);
                }
                if !inline {
                    ndt.ty = Some(build_decl(types));
                }
            };

            let reference = NamedDataType::init(
                id,
                version,
                instantiation_generics,
                identities,
                has_const_param,
                false,
                generic_substitution_base,
                location,
                types,
                &build_ndt,
                &build_concrete,
            );
            types.set_generic_substitution_cursor(generic_substitution_after);
            DataType::Reference(reference)
        };

        if inline {
            datatype::inline(self, run)
        } else {
            run(self)
        }
    }

    /// Registers a generic, const-generic, or `#[specta(inline)]` container with static generic definitions.
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_generic(
        &mut self,
        meta: &'static GM<'static>,
        params: &[P],
        concrete: &Body<'_>,
        declaration: &Body<'_>,
    ) -> DataType {
        self.define_generic_with(meta, Cow::Borrowed(meta.5), params, concrete, declaration)
    }

    /// Registers a generic container whose generic parameters declare defaults.
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_generic_defaults(
        &mut self,
        meta: &'static GM<'static>,
        defaults: &[GD<'_>],
        params: &[P],
        concrete: &Body<'_>,
        declaration: &Body<'_>,
    ) -> DataType {
        let mut resolved = Vec::with_capacity(defaults.len());
        for def in defaults {
            let (name, default) = match *def {
                GD::P(name) => (name, None),
                GD::D(name, resolve, flags) => (name, resolve_plain_ty(self, resolve, flags)),
                GD::DR(name, type_name, resolve, slots) => {
                    (name, resolve_decl_ty(self, type_name, resolve, 0, slots))
                }
            };
            resolved.push(GenericDefinition::new(Cow::Borrowed(name), default));
        }

        self.define_generic_with(meta, Cow::Owned(resolved), params, concrete, declaration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(name: &str) -> u128 {
        let mut buf = [0u8; 16];
        buf[..name.len()].copy_from_slice(name.as_bytes());
        u128::from_le_bytes(buf)
    }

    #[test]
    fn placeholder_decodes_single_ascii_and_multibyte_names() {
        assert_eq!(decode_placeholder_name(pack("T")), Cow::Borrowed("T"));
        assert_eq!(decode_placeholder_name(pack("U")), Cow::Borrowed("U"));
        assert_eq!(decode_placeholder_name(pack("Item")), Cow::Borrowed("Item"));
        assert_eq!(
            decode_placeholder_name(pack("SixteenCharParam")),
            Cow::Borrowed("SixteenCharParam")
        );
    }

    #[test]
    fn static_id_addresses_are_distinct() {
        static A: Id = Id::new("m", "Twin");
        static B: Id = Id::new("m", "Twin");
        assert_ne!(A.addr(), B.addr());
        assert_eq!(A.display(), "m::Twin");
    }
}
