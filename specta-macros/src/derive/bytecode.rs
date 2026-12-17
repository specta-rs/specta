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

use proc_macro2::{Delimiter, Group, Punct, Spacing, Span, TokenStream, TokenTree};

use super::attr::parse::invisible;
use quote::ToTokens;
use syn::Type;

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

/// A type resolved by `<T as __T>::definition`.
pub(crate) type Resolve = Type;

/// A type named by `::std::any::type_name::<T>`.
pub(crate) type TypeName = Type;

/// One generic-substitution slot (`GenericSubstitutionSlot` at runtime).
#[derive(Clone)]
pub(crate) enum Slot {
    /// An enclosing parameter, named by its concrete type's `type_name`.
    G(syn::Ident),
    /// A compound argument with nested slots.
    N(Vec<Slot>),
    /// An argument that mentions no enclosing parameter.
    S,
}

/// One instruction. Documented on the runtime `Op` in `specta/src/internal.rs`,
/// whose variant names it shares.
///
/// Ops live only while one derive expands, so their size does not matter.
#[derive(Clone)]
#[allow(clippy::upper_case_acronyms, clippy::large_enum_variant)]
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
                Slot::G(param) => {
                    self.tag('G');
                    self.str(&param.to_string());
                    self.tns.push(Type::Path(syn::TypePath {
                        attrs: Vec::new(),
                        qself: None,
                        path: param.clone().into(),
                    }));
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
}

/// Writes `&[<T0 as __T>::definition, ...]` into `out`.
///
/// Every type's tokens are written straight into one stream: interpolating a
/// separately built `TokenStream` per element costs several round trips
/// through the compiler's proc-macro bridge each (see `invisible`).
pub(crate) fn resolver_table(out: &mut TokenStream, fns: &[Type], ty_trait: &syn::Ident) {
    let as_ = TokenTree::Ident(syn::Ident::new("as", Span::call_site()));
    let ty_trait = TokenTree::Ident(ty_trait.clone());
    let definition = TokenTree::Ident(syn::Ident::new("definition", Span::call_site()));
    table(out, fns, |ty, out| {
        out.extend([punct('<')]);
        push_type(ty, out);
        out.extend([
            as_.clone(),
            ty_trait.clone(),
            punct('>'),
            joint(':'),
            punct(':'),
            definition.clone(),
        ]);
    })
}

/// Writes `&[::std::any::type_name::<T0>, ...]` into `out`.
pub(crate) fn type_name_table(out: &mut TokenStream, tns: &[Type]) {
    let path =
        ["std", "any", "type_name"].map(|segment| syn::Ident::new(segment, Span::call_site()));
    table(out, tns, |ty, out| {
        for segment in &path {
            out.extend([joint(':'), punct(':'), TokenTree::Ident(segment.clone())]);
        }
        out.extend([joint(':'), punct(':'), punct('<')]);
        push_type(ty, out);
        out.extend([punct('>')]);
    })
}

/// A type's tokens. A field type kept as its tokens (`Type::Verbatim`, see
/// `input.rs`) is written as one invisible group: appending the stream itself
/// would flush both streams through the proc-macro bridge. So is a verbatim
/// generic argument of a path (`input.rs` keeps `Option<...>`'s that way).
fn push_type(ty: &Type, out: &mut TokenStream) {
    match ty {
        Type::Verbatim(tokens) => out.extend([invisible(tokens.clone())]),
        Type::Path(syn::TypePath { qself: None, path, .. }) => {
            path.leading_colon.to_tokens(out);
            for pair in path.segments.pairs() {
                let segment = pair.value();
                segment.ident.to_tokens(out);
                match &segment.arguments {
                    syn::PathArguments::AngleBracketed(arguments) => {
                        arguments.colon2_token.to_tokens(out);
                        arguments.lt_token.to_tokens(out);
                        for argument in arguments.args.pairs() {
                            match argument.value() {
                                syn::GenericArgument::Type(ty) => push_type(ty, out),
                                argument => argument.to_tokens(out),
                            }
                            argument.punct().to_tokens(out);
                        }
                        arguments.gt_token.to_tokens(out);
                    }
                    arguments => arguments.to_tokens(out),
                }
                pair.punct().to_tokens(out);
            }
        }
        ty => ty.to_tokens(out),
    }
}

fn table(out: &mut TokenStream, items: &[Type], mut item: impl FnMut(&Type, &mut TokenStream)) {
    let mut inner = TokenStream::new();
    for (index, ty) in items.iter().enumerate() {
        if index > 0 {
            inner.extend([punct(',')]);
        }
        item(ty, &mut inner);
    }
    out.extend([
        punct('&'),
        TokenTree::Group(Group::new(Delimiter::Bracket, inner)),
    ]);
}

fn punct(ch: char) -> TokenTree {
    TokenTree::Punct(Punct::new(ch, Spacing::Alone))
}

fn joint(ch: char) -> TokenTree {
    TokenTree::Punct(Punct::new(ch, Spacing::Joint))
}
