//! The bytecode string `#[derive(Type)]` describes a container with.
//!
//! The derive used to emit each container as a table of Rust values (tuples,
//! `Op` enum constructors, string literals). Every element of such a table is an
//! expression rustc has to resolve, type-check, borrow-check and const-evaluate,
//! even though nothing but the `fn` pointers needs the type system. Encoding the
//! rest into one string literal leaves rustc a single constant plus a slice of
//! `fn` pointers.
//!
//! [`Encoder`] is mirrored by `Reader` in `specta/src/internal.rs`: numbers are
//! decimal and end in `:`, a string is its byte length followed by its bytes,
//! and resolvers (`<T as Type>::definition`) and `type_name` functions are
//! collected into two `fn` tables in the order the reader takes them.

use std::fmt::Write;

use proc_macro2::{Literal, TokenStream, TokenTree};

/// Runtime attribute keys, encoded as their index.
///
/// Mirrors `KEYS` in `specta/src/internal.rs`. Both crates are published
/// together, pinned with `=`.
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

/// A resolver expression: `<T as __T>::definition`.
pub(crate) type Resolve = TokenStream;

/// A `type_name` expression: `::std::any::type_name::<T>`.
pub(crate) type TypeName = TokenStream;

/// One generic-substitution slot (`GenericSubstitutionSlot` at runtime).
#[derive(Clone)]
pub(crate) enum Slot {
    /// An enclosing parameter: its concrete type's `type_name` and its name.
    G(TypeName, String),
    /// A compound argument with nested slots.
    N(Vec<Slot>),
    /// An argument that mentions no enclosing parameter.
    S,
}

/// One instruction. Documented on the runtime `Op` in `specta/src/internal.rs`,
/// whose variant names it shares.
#[derive(Clone)]
#[allow(clippy::upper_case_acronyms)]
pub(crate) enum Op {
    Key(String, u32),
    SU,
    SN,
    SG,
    E,
    O(Resolve, u8),
    OD(TypeName, Resolve, Vec<Slot>),
    C,
    V(String, u8),
    VU(String, u8),
    VN(String, u8),
    /// A skipped field has no resolver.
    F(String, Option<Resolve>, u8),
    U(Option<Resolve>, u8),
    FD(String, TypeName, Resolve, u8, Vec<Slot>),
    Doc(String),
    Dep(Option<String>, String),
    AB(&'static str),
    AS(&'static str, String),
    AS2(&'static str, &'static str, String),
    AL(&'static str, Vec<String>),
    AT(&'static str, Resolve),
    ATI(&'static str, Resolve),
    ATR(&'static str, TypeName, Resolve),
    ATS(&'static str, TypeName, Resolve, Vec<Slot>),
}

/// Accumulates the bytecode string and the two `fn` tables it refers to.
#[derive(Default)]
pub(crate) struct Encoder {
    pub(crate) code: String,
    pub(crate) fns: Vec<Resolve>,
    pub(crate) tns: Vec<TypeName>,
}

impl Encoder {
    pub(crate) fn tag(&mut self, tag: char) {
        self.code.push(tag);
    }

    pub(crate) fn num(&mut self, n: usize) {
        write!(self.code, "{n}:").expect("writing to a String cannot fail");
    }

    pub(crate) fn str(&mut self, s: &str) {
        self.num(s.len());
        self.code.push_str(s);
    }

    fn key(&mut self, key: &str) {
        let index = KEYS
            .iter()
            .position(|k| *k == key)
            .expect("runtime attribute key missing from `KEYS`");
        self.num(index);
    }

    pub(crate) fn slots(&mut self, slots: &[Slot]) {
        self.num(slots.len());
        for slot in slots {
            match slot {
                Slot::G(type_name, name) => {
                    self.tag('G');
                    self.str(name);
                    self.tns.push(type_name.clone());
                }
                Slot::N(nested) => {
                    self.tag('N');
                    self.slots(nested);
                }
                Slot::S => self.tag('S'),
            }
        }
    }

    pub(crate) fn ops(&mut self, ops: &[Op]) {
        for op in ops {
            self.op(op);
        }
    }

    pub(crate) fn op(&mut self, op: &Op) {
        match op {
            Op::Key(key, version) => {
                self.tag('K');
                self.str(key);
                self.num(*version as usize);
            }
            Op::SU => self.tag('u'),
            Op::SN => self.tag('n'),
            Op::SG => self.tag('g'),
            Op::E => self.tag('e'),
            Op::C => self.tag('c'),
            Op::O(resolve, flags) => {
                self.tag('O');
                self.num((*flags).into());
                self.fns.push(resolve.clone());
            }
            Op::OD(type_name, resolve, slots) => {
                self.tag('Q');
                self.tns.push(type_name.clone());
                self.fns.push(resolve.clone());
                self.slots(slots);
            }
            Op::V(name, flags) | Op::VU(name, flags) | Op::VN(name, flags) => {
                self.tag(match op {
                    Op::V(..) => 'V',
                    Op::VU(..) => 'W',
                    _ => 'X',
                });
                self.str(name);
                self.num((*flags).into());
            }
            Op::F(name, resolve, flags) => {
                self.tag('F');
                self.str(name);
                self.num((*flags).into());
                self.fns.extend(resolve.iter().cloned());
            }
            Op::U(resolve, flags) => {
                self.tag('U');
                self.num((*flags).into());
                self.fns.extend(resolve.iter().cloned());
            }
            Op::FD(name, type_name, resolve, flags, slots) => {
                self.tag('D');
                self.str(name);
                self.num((*flags).into());
                self.tns.push(type_name.clone());
                self.fns.push(resolve.clone());
                self.slots(slots);
            }
            Op::Doc(docs) => {
                self.tag('d');
                self.str(docs);
            }
            Op::Dep(since, note) => {
                self.tag('Z');
                match since {
                    Some(since) => self.str(since),
                    None => self.tag('-'),
                }
                self.str(note);
            }
            Op::AB(key) => {
                self.tag('b');
                self.key(key);
            }
            Op::AS(key, value) => {
                self.tag('s');
                self.key(key);
                self.str(value);
            }
            Op::AS2(ser, de, value) => {
                self.tag('S');
                self.key(ser);
                self.key(de);
                self.str(value);
            }
            Op::AL(key, values) => {
                self.tag('l');
                self.key(key);
                self.num(values.len());
                for value in values {
                    self.str(value);
                }
            }
            Op::AT(key, resolve) | Op::ATI(key, resolve) => {
                self.tag(if matches!(op, Op::AT(..)) { 't' } else { 'i' });
                self.key(key);
                self.fns.push(resolve.clone());
            }
            Op::ATR(key, type_name, resolve) => {
                self.tag('r');
                self.key(key);
                self.tns.push(type_name.clone());
                self.fns.push(resolve.clone());
            }
            Op::ATS(key, type_name, resolve, slots) => {
                self.tag('R');
                self.key(key);
                self.tns.push(type_name.clone());
                self.fns.push(resolve.clone());
                self.slots(slots);
            }
        }
    }

    /// Appends `other`'s bytecode and `fn` tables directly.
    pub(crate) fn append(&mut self, other: Encoder) {
        self.code.push_str(&other.code);
        self.fns.extend(other.fns);
        self.tns.extend(other.tns);
    }

    /// Appends `inner` as a section: `len:fns:tns:` followed by its bytes.
    pub(crate) fn section(&mut self, inner: Encoder) {
        self.num(inner.code.len());
        self.num(inner.fns.len());
        self.num(inner.tns.len());
        self.code.push_str(&inner.code);
        self.fns.extend(inner.fns);
        self.tns.extend(inner.tns);
    }

    /// The bytecode as a string literal.
    pub(crate) fn literal(&self) -> Literal {
        Literal::string(&self.code)
    }
}

/// Replaces every type parameter in `tokens` with its placeholder.
///
/// An ident right after `::` or `'` is a path segment or a lifetime, never the
/// parameter itself, so it is left alone.
pub(crate) fn substitute_params(
    tokens: &TokenStream,
    params: &[(&syn::Ident, TokenStream)],
) -> TokenStream {
    let mut out = TokenStream::new();
    let mut after_path_sep = false;
    for tree in tokens.clone() {
        let next_after_sep =
            matches!(&tree, TokenTree::Punct(p) if p.as_char() == ':' || p.as_char() == '\'');
        match tree {
            TokenTree::Ident(ident) if !after_path_sep => {
                match params.iter().find(|(param, _)| **param == ident) {
                    Some((_, placeholder)) => out.extend(placeholder.clone()),
                    None => out.extend([TokenTree::Ident(ident)]),
                }
            }
            TokenTree::Group(group) => {
                let mut new = proc_macro2::Group::new(
                    group.delimiter(),
                    substitute_params(&group.stream(), params),
                );
                new.set_span(group.span());
                out.extend([TokenTree::Group(new)]);
            }
            tree => out.extend([tree]),
        }
        after_path_sep = next_after_sep;
    }
    out
}
