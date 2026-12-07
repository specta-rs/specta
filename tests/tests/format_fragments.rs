//! The traversal rule every exporter's fragment walk shares with
//! `specta::Types::format`.
//!
//! An exporter formats a datatype outside the graph (`inline`, a framework
//! runtime's `inline`) with its own walk, because only it can see inside its
//! opaque types. That walk must still follow the shared rule:
//!
//! - a `DataType::Generic` is never passed to the formatter,
//! - an owned result that differs from its input ends the walk at that node,
//! - a borrowed result, or an owned result equal to its input, has its
//!   children formatted.
//!
//! https://github.com/specta-rs/specta/pull/645

use std::borrow::Cow;

use specta::{
    Format, FormatError, Types,
    datatype::{DataType, Generic, List, Primitive},
};

/// Rewrites `i8` to `String` and a whole `Vec<bool>` to `Vec<i8>`, and
/// returns an equal clone of every other node, as a leaf formatter commonly
/// does. It rejects a generic, which it must never see.
#[derive(Clone, Copy)]
struct Contract;

const GENERIC_SEEN: &str = "the formatter received a generic";

impl Format for Contract {
    fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
        Ok(Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, FormatError> {
        Ok(Cow::Owned(match dt {
            DataType::Generic(_) => return Err(GENERIC_SEEN.into()),
            DataType::Primitive(Primitive::i8) => Primitive::str.into(),
            DataType::List(list) if *list.ty == DataType::Primitive(Primitive::bool) => {
                List::new(Primitive::i8.into()).into()
            }
            dt => dt.clone(),
        }))
    }
}

/// `Vec<i8>`: the list is returned as an equal clone, so its element is
/// formatted.
fn leaf() -> DataType {
    List::new(Primitive::i8.into()).into()
}

/// `Vec<bool>`: rewritten whole to `Vec<i8>`, which must not be formatted
/// again, so the element stays `i8`.
fn rewritten() -> DataType {
    List::new(Primitive::bool.into()).into()
}

/// `Vec<T>`: the generic must not reach the formatter.
fn generic() -> DataType {
    List::new(Generic::new("T".into()).into()).into()
}

/// Checks the rule against one exporter. `string` and `int8` are how the
/// exporter renders `String` and `i8`.
fn check(render: impl Fn(DataType) -> Result<String, String>, string: &str, int8: &str) {
    // Framework runtimes render the fragment on a line naming it, among
    // runtime helpers that may mention either type.
    let render = |dt| {
        render(dt).map(|output| {
            output
                .lines()
                .find(|line| line.contains("ragment"))
                .map_or(output.clone(), str::to_owned)
        })
    };

    let leaf = render(leaf()).expect("a leaf rewrite renders");
    assert!(
        leaf.contains(string),
        "i8 inside an unchanged node is formatted: {leaf}"
    );

    let rewritten = render(rewritten()).expect("a subtree rewrite renders");
    assert!(
        rewritten.contains(int8) && !rewritten.contains(string),
        "a rewritten subtree is not formatted again: {rewritten}"
    );

    if let Err(err) = render(generic()) {
        assert!(
            !err.contains(GENERIC_SEEN),
            "a generic reached the formatter: {err}"
        );
    }
}

#[test]
fn rust_inline() {
    check(
        |dt| {
            specta_rust::Rust::default()
                .inline(&Types::default(), &dt, Contract)
                .map_err(|err| err.to_string())
        },
        "String",
        "i8",
    );
}

#[test]
fn java_inline() {
    check(
        |dt| {
            specta_java::Java::default()
                .inline(&Types::default(), &dt, Contract)
                .map_err(|err| err.to_string())
        },
        "String",
        "Byte",
    );
}

#[test]
fn typescript_framework_inline() {
    check(
        |dt| {
            specta_typescript::Exporter::from(specta_typescript::Typescript::default())
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "export type Fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), Contract)
                .map_err(|err| err.to_string())
        },
        "Fragment = string[]",
        "Fragment = number[]",
    );
}

#[test]
fn zod_framework_inline() {
    check(
        |dt| {
            specta_zod::Zod::default()
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), Contract)
                .map_err(|err| err.to_string())
        },
        "z.string()",
        "z.int()",
    );
}

#[test]
fn valibot_framework_inline() {
    check(
        |dt| {
            specta_valibot::Valibot::default()
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), Contract)
                .map_err(|err| err.to_string())
        },
        "v.string()",
        "v.number()",
    );
}

#[test]
fn effect_framework_inline() {
    check(
        |dt| {
            specta_effect::Effect::default()
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), Contract)
                .map_err(|err| err.to_string())
        },
        "Schema.String",
        "Schema.Int",
    );
}
