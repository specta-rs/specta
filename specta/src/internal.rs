//! Hidden runtime builders called by `#[derive(Type)]`.
//!
//! Derived implementations describe their shape as one bytecode string plus
//! the `fn` pointers it refers to, instead of emitting imperative builder code
//! per field and variant. Every derived type compiles to a single call into the
//! non-generic builders here, which decode the string with [`Reader`] rather
//! than monomorphising builder chains, drop flags, and cleanup paths per field.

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

/// Process-unique static marker whose address identifies one built-in
/// `impl_ndt!` declaration.
///
/// The 1-byte [`AtomicU8`] makes it a non-zero-sized, interior-mutable global
/// that LLVM and linkers cannot merge with another. `#[derive(Type)]` uses a
/// `static mut _M: u8` marker instead, which rustc checks far more cheaply.
pub struct Id {
    #[allow(dead_code)]
    pin: AtomicU8,
    pub(crate) name: &'static str,
}

impl Id {
    pub const fn new(name: &'static str) -> Self {
        Self {
            pin: AtomicU8::new(0),
            name,
        }
    }
}

/// Function pointer that resolves a type to its [`DataType`].
pub type ResolveFn = fn(&mut Types) -> DataType;

/// Function pointer returning a type's [`std::any::type_name`].
///
/// Passing the function pointer rather than calling `type_name::<T>()` inline
/// keeps every table the derive emits const-promotable on stable toolchains,
/// where `const_type_name` is not yet stabilized.
pub type TypeNameFn = fn() -> &'static str;

/// Field was declared as `Option<T>` (`specta:nullable`).
pub const FIELD_NULLABLE: u8 = 1 << 0;
/// Field was marked optional (`#[specta(optional)]` / `#[specta(default)]`).
pub const FIELD_OPTIONAL: u8 = 1 << 1;
/// Field type should be resolved inline (`#[specta(inline)]`).
pub const FIELD_INLINE: u8 = 1 << 2;
/// Field type was overridden (`#[specta(type = ...)]` -> `specta:type_override`).
pub const FIELD_TYPE_OVERRIDE: u8 = 1 << 3;
/// Field is skipped (`Field::ty = None`). It has no resolver in the `fn` table.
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
/// A generic parameter declares a default, so the declaration's generic list
/// is resolved on every call instead of being read when the declaration is built.
pub const GENERIC_HAS_DEFAULTS: u8 = 1 << 3;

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

/// Placeholder resolver standing in for a skipped field. Never invoked.
pub fn skip(_: &mut Types) -> DataType {
    unreachable!("skipped field type is never resolved")
}

/// Builds a `DataType::Generic` for a fallback placeholder type (`name.len() > 16`).
pub fn generic(name: &'static str) -> DataType {
    DataType::Generic(Generic::new(Cow::Borrowed(name)))
}

/// Compact parameter descriptor for built-in `impl_ndt!` implementations.
#[derive(Copy, Clone)]
pub(crate) enum BuiltinParam {
    Resolved(&'static str, TypeNameFn, ResolveFn),
    Generic(&'static str, TypeNameFn),
}

/// Runtime attribute keys the derive emits, addressed by their index.
///
/// Mirrored by `KEYS` in `specta-macros/src/derive/bytecode.rs`; the two crates
/// are released together (pinned with `=`), so the order only has to agree
/// within one release.
const KEYS: &[&str] = &[
    "specta:type_override",
    "specta:serde_newtype_skip_ignored",
    "serde:container:rename_serialize",
    "serde:container:rename_deserialize",
    "serde:container:rename_all_serialize",
    "serde:container:rename_all_deserialize",
    "serde:container:rename_all_fields_serialize",
    "serde:container:rename_all_fields_deserialize",
    "serde:container:tag",
    "serde:container:content",
    "serde:container:untagged",
    "serde:container:default",
    "serde:container:transparent",
    "serde:container:deny_unknown_fields",
    "serde:container:from_type_src",
    "serde:container:from_resolved",
    "serde:container:try_from_type_src",
    "serde:container:try_from_resolved",
    "serde:container:into_type_src",
    "serde:container:into_resolved",
    "serde:container:variant_identifier",
    "serde:container:field_identifier",
    "serde:variant:rename_serialize",
    "serde:variant:rename_deserialize",
    "serde:variant:aliases",
    "serde:variant:rename_all_serialize",
    "serde:variant:rename_all_deserialize",
    "serde:variant:skip_serializing",
    "serde:variant:skip_deserializing",
    "serde:variant:has_serialize_with",
    "serde:variant:has_deserialize_with",
    "serde:variant:has_with",
    "serde:variant:other",
    "serde:variant:untagged",
    "serde:field:rename_serialize",
    "serde:field:rename_deserialize",
    "serde:field:aliases",
    "serde:field:default",
    "serde:field:flatten",
    "serde:field:skip_serializing",
    "serde:field:skip_deserializing",
    "serde:field:skip_serializing_if",
    "serde:field:has_serialize_with",
    "serde:field:has_deserialize_with",
    "serde:field:has_with",
];

/// One decoded bytecode instruction describing a derived container, its
/// variants, fields, docs, deprecation, and format-agnostic runtime attributes.
#[allow(clippy::upper_case_acronyms)]
enum Op {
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
    OD(TypeNameFn, ResolveFn, Vec<GenericSubstitutionSlot>),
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
    FD(
        &'static str,
        TypeNameFn,
        ResolveFn,
        u8,
        Vec<GenericSubstitutionSlot>,
    ),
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
    AL(&'static str, Vec<&'static str>),
    /// Resolved `DataType` attribute on the current target.
    AT(&'static str, ResolveFn),
    /// Resolved `DataType` attribute isolated in an empty substitution scope.
    ATI(&'static str, ResolveFn),
    /// Resolved `DataType` attribute via `define_root`.
    ATR(&'static str, TypeNameFn, ResolveFn),
    /// Resolved `DataType` attribute via `define_root` with substitution slots.
    ATS(
        &'static str,
        TypeNameFn,
        ResolveFn,
        Vec<GenericSubstitutionSlot>,
    ),
}

/// Reads the bytecode string `#[derive(Type)]` emits.
///
/// The derive describes a container as one `&'static str` plus the `fn`
/// pointers it needs instead of as a table of Rust values: a string literal is a
/// single constant to rustc, while every tuple, enum constructor and string in a
/// table was its own expression to type-check, borrow-check and const-evaluate.
///
/// Numbers are decimal and end in `:`. A string is its byte length followed by
/// its bytes, so names and docs are borrowed straight out of `code`. Resolvers
/// and `type_name` functions are taken from `fns`/`tns` in the order they are
/// encoded. `specta-macros/src/derive/bytecode.rs` is the encoder.
#[derive(Clone, Copy)]
struct Reader<'a> {
    code: &'static str,
    pos: usize,
    fns: &'a [ResolveFn],
    tns: &'a [TypeNameFn],
}

impl<'a> Reader<'a> {
    fn new(code: &'static str, fns: &'a [ResolveFn], tns: &'a [TypeNameFn]) -> Self {
        Self {
            code,
            pos: 0,
            fns,
            tns,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.code.as_bytes().get(self.pos).copied()
    }

    fn byte(&mut self) -> u8 {
        let byte = self.code.as_bytes()[self.pos];
        self.pos += 1;
        byte
    }

    fn num(&mut self) -> usize {
        let mut n = 0;
        loop {
            match self.byte() {
                b':' => return n,
                digit => n = n * 10 + usize::from(digit - b'0'),
            }
        }
    }

    fn flags(&mut self) -> u8 {
        self.num() as u8
    }

    fn str(&mut self) -> &'static str {
        let len = self.num();
        let s = &self.code[self.pos..self.pos + len];
        self.pos += len;
        s
    }

    fn opt_str(&mut self) -> Option<&'static str> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
            None
        } else {
            Some(self.str())
        }
    }

    fn key(&mut self) -> &'static str {
        KEYS[self.num()]
    }

    fn resolve(&mut self) -> ResolveFn {
        let (&f, rest) = self.fns.split_first().expect("resolver table is exhausted");
        self.fns = rest;
        f
    }

    fn type_name(&mut self) -> TypeNameFn {
        let (&f, rest) = self
            .tns
            .split_first()
            .expect("type name table is exhausted");
        self.tns = rest;
        f
    }

    fn slots(&mut self) -> Vec<GenericSubstitutionSlot> {
        let len = self.num();
        let mut slots = Vec::with_capacity(len);
        for _ in 0..len {
            slots.push(match self.byte() {
                b'G' => {
                    let generic = self.str();
                    GenericSubstitutionSlot::Generic {
                        name: self.type_name()(),
                        generic: Generic::new(Cow::Borrowed(generic)),
                    }
                }
                b'N' => GenericSubstitutionSlot::Nested(self.slots()),
                b'S' => GenericSubstitutionSlot::Skip,
                _ => unreachable!("invalid substitution slot"),
            });
        }
        slots
    }

    /// Splits off a section (`len:fns:tns:` followed by `len` bytes) as its own reader.
    fn section(&mut self) -> Self {
        let len = self.num();
        let fn_count = self.num();
        let tn_count = self.num();
        let code = &self.code[self.pos..self.pos + len];
        self.pos += len;
        let (fns, rest) = self.fns.split_at(fn_count);
        self.fns = rest;
        let (tns, rest) = self.tns.split_at(tn_count);
        self.tns = rest;
        Self::new(code, fns, tns)
    }

    /// One generic instantiation parameter: `(name, type_name, definition)`, or
    /// `None` for a parameter the implementation does not resolve.
    fn param(&mut self) -> Option<(&'static str, TypeNameFn, ResolveFn)> {
        match self.byte() {
            b'R' => {
                let name = self.str();
                Some((name, self.type_name(), self.resolve()))
            }
            b'S' => None,
            _ => unreachable!("invalid generic parameter"),
        }
    }

    fn is_body_header(&self) -> bool {
        matches!(self.peek(), Some(b'u' | b'n' | b'g' | b'e' | b'O' | b'Q'))
    }

    fn op(&mut self) -> Option<Op> {
        let op = match self.peek()? {
            b'K' => {
                self.pos += 1;
                let key = self.str();
                Op::Key(key, self.num() as u32)
            }
            b'u' => {
                self.pos += 1;
                Op::SU
            }
            b'n' => {
                self.pos += 1;
                Op::SN
            }
            b'g' => {
                self.pos += 1;
                Op::SG
            }
            b'e' => {
                self.pos += 1;
                Op::E
            }
            b'c' => {
                self.pos += 1;
                Op::C
            }
            b'O' => {
                self.pos += 1;
                let flags = self.flags();
                Op::O(self.resolve(), flags)
            }
            b'Q' => {
                self.pos += 1;
                let type_name = self.type_name();
                let resolve = self.resolve();
                Op::OD(type_name, resolve, self.slots())
            }
            b'V' => {
                self.pos += 1;
                let name = self.str();
                Op::V(name, self.flags())
            }
            b'W' => {
                self.pos += 1;
                let name = self.str();
                Op::VU(name, self.flags())
            }
            b'X' => {
                self.pos += 1;
                let name = self.str();
                Op::VN(name, self.flags())
            }
            b'F' => {
                self.pos += 1;
                let name = self.str();
                let flags = self.flags();
                Op::F(name, self.field_resolver(flags), flags)
            }
            b'U' => {
                self.pos += 1;
                let flags = self.flags();
                Op::U(self.field_resolver(flags), flags)
            }
            b'D' => {
                self.pos += 1;
                let name = self.str();
                let flags = self.flags();
                let type_name = self.type_name();
                let resolve = self.resolve();
                Op::FD(name, type_name, resolve, flags, self.slots())
            }
            b'd' => {
                self.pos += 1;
                Op::Doc(self.str())
            }
            b'Z' => {
                self.pos += 1;
                let since = self.opt_str();
                Op::Dep(since, self.str())
            }
            b'b' => {
                self.pos += 1;
                Op::AB(self.key())
            }
            b's' => {
                self.pos += 1;
                let key = self.key();
                Op::AS(key, self.str())
            }
            b'S' => {
                self.pos += 1;
                let ser = self.key();
                let de = self.key();
                Op::AS2(ser, de, self.str())
            }
            b'l' => {
                self.pos += 1;
                let key = self.key();
                let len = self.num();
                Op::AL(key, (0..len).map(|_| self.str()).collect())
            }
            b't' => {
                self.pos += 1;
                let key = self.key();
                Op::AT(key, self.resolve())
            }
            b'i' => {
                self.pos += 1;
                let key = self.key();
                Op::ATI(key, self.resolve())
            }
            b'r' => {
                self.pos += 1;
                let key = self.key();
                let type_name = self.type_name();
                Op::ATR(key, type_name, self.resolve())
            }
            b'R' => {
                self.pos += 1;
                let key = self.key();
                let type_name = self.type_name();
                let resolve = self.resolve();
                Op::ATS(key, type_name, resolve, self.slots())
            }
            _ => unreachable!("invalid derive bytecode"),
        };
        Some(op)
    }

    /// A skipped field has no resolver in the table.
    fn field_resolver(&mut self, flags: u8) -> ResolveFn {
        if flags & FIELD_SKIP != 0 {
            skip
        } else {
            self.resolve()
        }
    }

    /// The declaration's generic parameter list. Defaults are resolved here.
    fn generics(&mut self, types: &mut Types) -> Vec<GenericDefinition> {
        let len = self.num();
        let mut generics = Vec::with_capacity(len);
        for _ in 0..len {
            let tag = self.byte();
            let name = self.str();
            let default = match tag {
                b'P' => None,
                b'D' => {
                    let flags = self.flags();
                    resolve_plain_ty(types, self.resolve(), flags)
                }
                b'R' => {
                    let type_name = self.type_name();
                    let resolve = self.resolve();
                    let slots = self.slots();
                    resolve_decl_ty(types, type_name, resolve, 0, &slots)
                }
                _ => unreachable!("invalid generic definition"),
            };
            generics.push(GenericDefinition::new(Cow::Borrowed(name), default));
        }
        generics
    }
}

/// Splits a derive's `len:code` + `module_path::Name` source into the path and
/// the bytecode.
///
/// The bytecode comes first because the derive cannot know the module path
/// (`concat!(module_path!(), ..)` appends it), and its length prefix finds the
/// path without scanning.
fn split_source(source: &'static str) -> (&'static str, &'static str) {
    let mut reader = Reader::new(source, &[], &[]);
    let code = reader.str();
    (&source[reader.pos..], code)
}

/// Splits `module_path::Name` into its module path and name.
fn split_path(path: &'static str) -> (&'static str, &'static str) {
    path.rsplit_once("::").unwrap_or(("", path))
}

fn dep_from_spec(since: Option<&'static str>, note: &'static str) -> Deprecated {
    Deprecated::with_since_note(since.map(Cow::Borrowed), Cow::Borrowed(note))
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
    slots: &[GenericSubstitutionSlot],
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
                types
                    .with_generic_substitution(slots, |types| types.define_root_with(name, resolve))
            }
        })
    } else if slots.is_empty() {
        types.define_root_with(name, resolve)
    } else {
        types.with_generic_substitution(slots, |types| types.define_root_with(name, resolve))
    };

    Some(dt)
}

fn apply_attr_op(types: &mut Types, target: &mut Attributes, op: &Op) {
    match *op {
        Op::AB(key) => target.insert_bool(key, true),
        Op::AS(key, value) => target.insert(key, value.to_owned()),
        Op::AS2(key1, key2, value) => {
            target.insert(key1, value.to_owned());
            target.insert(key2, value.to_owned());
        }
        Op::AL(key, ref values) => {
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
        Op::ATS(key, type_name, resolve, ref slots) => {
            let dt = types.with_generic_substitution(slots, |types| {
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

/// Reads the ops in front of a non-generic container's body header: its
/// deprecation and declaration attributes.
fn read_decl_prefix(reader: &mut Reader<'_>) -> Vec<Op> {
    let mut decl_ops = Vec::new();
    while !reader.is_body_header() {
        decl_ops.push(reader.op().expect("container body header"));
    }
    decl_ops
}

fn apply_decl_ops(types: &mut Types, ndt: &mut NamedDataType, decl_ops: &[Op]) {
    for op in decl_ops {
        match *op {
            Op::Dep(since, note) => ndt.deprecated = Some(dep_from_spec(since, note)),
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

/// Builds a container body: a body header op followed by its variants, fields
/// and attributes.
fn build_ops(types: &mut Types, mut reader: Reader<'_>) -> DataType {
    let header = reader.op().expect("body must start with a body header op");

    let mut builder = match header {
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
                    types.with_generic_substitution(&slots, |types| {
                        types.define_root_with(name, resolve)
                    })
                }
            });
        }
        _ => unreachable!("body must start with a body header op"),
    };

    let mut target = Target::Container;
    while let Some(op) = reader.op() {
        match op {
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
                let ty = resolve_decl_ty(types, type_name, resolve, flags, &slots);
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
                let dep = Box::new(dep_from_spec(since, note));
                match target {
                    Target::Variant => builder.current_variant_mut().deprecated = Some(dep),
                    Target::Field => builder.current_field_mut().deprecated = Some(dep),
                    Target::Container => {
                        unreachable!("container deprecation belongs in decl prefix")
                    }
                }
            }
            op => {
                let attrs = match target {
                    Target::Container => builder.container_attrs_mut(),
                    Target::Variant => &mut builder.current_variant_mut().attributes,
                    Target::Field => &mut builder.current_field_mut().attributes,
                };
                apply_attr_op(types, attrs, &op);
            }
        }
    }

    builder.into_datatype()
}

fn build_body_maybe_isolated(types: &mut Types, body: Reader<'_>, isolate: bool) -> DataType {
    if isolate {
        types.with_generic_substitution(&[], |types| build_ops(types, body))
    } else {
        build_ops(types, body)
    }
}

/// Generic parameters decoded on the stack before falling back to the heap.
const PARAM_STACK: usize = 8;

/// A generic container's concrete and declaration bodies, which follow its
/// metadata section: the concrete body, then the declaration body or a marker
/// reusing the concrete body's code.
fn read_bodies(mut reader: Reader<'_>) -> (Reader<'_>, Reader<'_>) {
    reader.section();
    let concrete = reader.section();
    let declaration = match reader.peek() {
        // The declaration is the concrete body itself.
        Some(b'=') => concrete,
        // The declaration reuses the concrete body's code with its own resolvers.
        Some(b'~') => {
            let (fns, _) = reader.fns.split_at(concrete.fns.len());
            let (tns, _) = reader.tns.split_at(concrete.tns.len());
            Reader::new(concrete.code, fns, tns)
        }
        _ => reader.section(),
    };
    (concrete, declaration)
}

impl Types {
    /// Registers a non-generic container described by `source` (see
    /// [`Types::__define`]).
    ///
    /// The bytecode is decoded only when the declaration is built: a repeated
    /// reference to a completed, unkeyed declaration returns without reading it.
    #[track_caller]
    fn define_code(
        &mut self,
        marker: *const u8,
        source: &'static str,
        fns: &[ResolveFn],
        tns: &[TypeNameFn],
    ) -> DataType {
        let (path, code) = split_source(source);
        let mut reader = Reader::new(code, fns, tns);
        let key = match reader.peek() {
            Some(b'K') => match reader.op() {
                Some(Op::Key(key, version)) => Some((key, version)),
                _ => unreachable!("a `K` byte starts a key"),
            },
            _ => None,
        };
        let (id, version) = NamedId::static_declaration(marker.addr(), path, key);

        if !self.should_inline && self.is_completed(&id, version) {
            return Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Reference {
                    generics: Vec::new(),
                },
            })
            .into();
        }

        let docs = reader.str();
        let decl_ops = read_decl_prefix(&mut reader);
        let build = |types: &mut Types| build_ops(types, reader);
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
                    let (module_path, name) = split_path(path);
                    ndt.name = Cow::Borrowed(name);
                    ndt.module_path = Cow::Borrowed(module_path);
                    ndt.docs = Cow::Borrowed(docs);
                    apply_decl_ops(types, ndt, &decl_ops);
                    ndt.ty = Some(build(types));
                },
                &build,
            )
            .into()
        })
    }

    /// Registers a non-generic container.
    ///
    /// `marker` is the address of a `static mut _M: u8` declared in
    /// `definition`. Being writable, it is never merged with another static, so
    /// its address identifies the `impl` block. It is never read or written.
    ///
    /// `source` is the bytecode (see [`Reader`]) as a length-prefixed string,
    /// followed by the declaration's path (`module_path::Name`). The bytecode
    /// holds any key, docs, deprecation and declaration attributes, then the
    /// body; everything after the key is decoded only on a cache miss.
    #[doc(hidden)]
    #[track_caller]
    pub fn __define(
        &mut self,
        marker: *const u8,
        source: &'static str,
        fns: &[ResolveFn],
    ) -> DataType {
        self.define_code(marker, source, fns, &[])
    }

    /// [`Types::__define`] for a container whose bytecode also names types by
    /// their [`std::any::type_name`].
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_tn(
        &mut self,
        marker: *const u8,
        source: &'static str,
        fns: &[ResolveFn],
        tns: &[TypeNameFn],
    ) -> DataType {
        self.define_code(marker, source, fns, tns)
    }

    /// Registers a generic, const-generic, or `#[specta(inline)]` container.
    ///
    /// `marker` and `source` are as for [`Types::__define`]; a `static` in a
    /// generic function is one item, so every instantiation shares the marker.
    /// The bytecode holds the flags, any key and the instantiation parameters,
    /// then three sections: the declaration metadata, the concrete body, and the
    /// declaration body (or a marker reusing the concrete body's code).
    ///
    /// The resolver and `type_name` tables arrive as one promoted pair rather
    /// than two slices: as separate arguments they pushed every instantiation's
    /// call past the eight argument registers, and a crate can have thousands
    /// of instantiations.
    #[doc(hidden)]
    #[track_caller]
    pub fn __define_generic(
        &mut self,
        marker: *const u8,
        source: &'static str,
        tables: &(&[ResolveFn], &[TypeNameFn]),
    ) -> DataType {
        let (path, code) = split_source(source);
        let (fns, tns) = *tables;
        let mut reader = Reader::new(code, fns, tns);

        // Flags and key come first: with the parameters, they are all a lookup of
        // a completed declaration reads.
        let gflags = reader.flags();
        let key = match reader.byte() {
            b'K' => {
                let key = reader.str();
                Some((key, reader.num() as u32))
            }
            _ => None,
        };

        // Every call resolves its parameters, so they are decoded once, on the
        // stack for up to eight.
        let param_count = reader.num();
        let mut param_buf: [Option<(&'static str, ResolveFn)>; PARAM_STACK] = [None; PARAM_STACK];
        let mut identity_buf = [""; PARAM_STACK];
        let mut param_vec = Vec::new();
        let mut identity_vec = Vec::new();
        let (params, identities): (&[_], &[&'static str]) = if param_count <= PARAM_STACK {
            let mut identity_count = 0;
            for slot in &mut param_buf[..param_count] {
                *slot = reader.param().map(|(name, type_name, definition)| {
                    identity_buf[identity_count] = type_name();
                    identity_count += 1;
                    (name, definition)
                });
            }
            (&param_buf[..param_count], &identity_buf[..identity_count])
        } else {
            for _ in 0..param_count {
                let param = reader.param().map(|(name, type_name, definition)| {
                    identity_vec.push(type_name());
                    (name, definition)
                });
                param_vec.push(param);
            }
            (&param_vec, &identity_vec)
        };

        // The metadata and body sections are only read when they are needed.
        let sections = reader;

        // A default may resolve a type, which has to happen on every call in the
        // caller's substitution scope. Without defaults the list is read only
        // when the declaration is built.
        let resolved_generics = (gflags & GENERIC_HAS_DEFAULTS != 0).then(|| {
            let mut meta = {
                let mut sections = sections;
                sections.section()
            };
            let generics = meta.generics(self);
            (generics, meta)
        });

        let (id, version) = NamedId::static_declaration(marker.addr(), path, key);
        let has_const_param = gflags & GENERIC_HAS_CONST_PARAM != 0;
        let inline = gflags & GENERIC_INLINE != 0;
        let isolate = gflags & GENERIC_ISOLATE_BODY != 0;

        let build_concrete =
            |types: &mut Types| build_body_maybe_isolated(types, read_bodies(sections).0, isolate);
        let build_decl =
            |types: &mut Types| build_body_maybe_isolated(types, read_bodies(sections).1, isolate);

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
        let mut instantiation_generics = Vec::with_capacity(identities.len());
        let mut identities_iter = identities.iter();
        for param in params {
            match *param {
                Some((name, definition)) => {
                    let identity = *identities_iter.next().expect("one identity per parameter");
                    instantiation_generics.push((
                        Generic::new(Cow::Borrowed(name)),
                        self.define_param_with(identity, definition),
                    ));
                }
                None => self.skip_param_slot(),
            }
        }

        if !inline && !self.should_inline && self.is_completed(&id, version) {
            // `NamedDataType::init` rewinds the substitution scope to the base
            // before checking the slot and the generic definition restores it to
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
                let (generics, mut meta) = match &resolved_generics {
                    Some((generics, meta)) => (generics.clone(), *meta),
                    None => {
                        let mut meta = {
                            let mut sections = sections;
                            sections.section()
                        };
                        (meta.generics(types), meta)
                    }
                };
                let (module_path, name) = split_path(path);
                ndt.name = Cow::Borrowed(name);
                ndt.module_path = Cow::Borrowed(module_path);
                ndt.generics = Cow::Owned(generics);
                ndt.docs = Cow::Borrowed(meta.str());
                if meta.peek() == Some(b'-') {
                    meta.byte();
                } else if let Some(Op::Dep(since, note)) = meta.op() {
                    ndt.deprecated = Some(dep_from_spec(since, note));
                }
                while let Some(op) = meta.op() {
                    apply_attr_op(types, &mut ndt.attributes, &op);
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
    fn reader_decodes_numbers_strings_and_sections() {
        // A string may contain the `:` and digits the framing uses.
        let mut reader = Reader::new("12:3:a:1-5:hello3:0:0:XYZ+", &[], &[]);
        assert_eq!(reader.num(), 12);
        assert_eq!(reader.str(), "a:1");
        assert_eq!(reader.opt_str(), None);
        assert_eq!(reader.opt_str(), Some("hello"));
        let section = reader.section();
        assert_eq!(section.code, "XYZ");
        assert_eq!(reader.peek(), Some(b'+'));
    }

    #[test]
    fn derive_source_splits_bytecode_from_path() {
        // The bytecode may contain anything, including `::`; its length finds the path.
        assert_eq!(
            split_source("10:doc::\0moremy_crate::module::Name"),
            ("my_crate::module::Name", "doc::\0more"),
        );
        assert_eq!(
            split_path("my_crate::module::Name"),
            ("my_crate::module", "Name")
        );
    }

    #[test]
    fn static_id_addresses_are_distinct() {
        static A: Id = Id::new("Twin");
        static B: Id = Id::new("Twin");
        assert!(!std::ptr::eq(&A, &B));
    }
}
