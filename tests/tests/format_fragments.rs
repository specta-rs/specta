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
    datatype::{DataType, Fields, Generic, List, NamedReferenceType, Primitive, Reference},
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
        r"z.string().refine((value) => !/[\uD800-\uDFFF]/u.test(value))",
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

/// A format that rejects a node holding an unresolved generic, the case the
/// removed "Unresolved generic reference" fallback used to swallow.
#[derive(Clone, Copy)]
struct RejectsGenerics;

const REJECTED: &str = "Unresolved generic reference: T";

fn holds_generic(dt: &DataType) -> bool {
    match dt {
        DataType::Generic(_) => true,
        DataType::List(list) => holds_generic(&list.ty),
        DataType::Map(map) => holds_generic(map.key_ty()) || holds_generic(map.value_ty()),
        DataType::Nullable(inner) => holds_generic(inner),
        DataType::Tuple(tuple) => tuple.elements.iter().any(holds_generic),
        DataType::Struct(strct) => fields_hold_generic(&strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter()
            .any(|(_, variant)| fields_hold_generic(&variant.fields)),
        DataType::Intersection(elements) => elements.iter().any(holds_generic),
        DataType::Reference(Reference::Named(reference)) => match &reference.inner {
            NamedReferenceType::Reference { generics, .. } => {
                generics.iter().any(|(_, ty)| holds_generic(ty))
            }
            NamedReferenceType::Inline { dt, .. } => holds_generic(dt),
            NamedReferenceType::Recursive(_) => false,
        },
        DataType::Primitive(_) | DataType::Reference(Reference::Opaque(_)) => false,
    }
}

fn fields_hold_generic(fields: &Fields) -> bool {
    match fields {
        Fields::Unit => false,
        Fields::Unnamed(fields) => fields
            .fields
            .iter()
            .filter_map(|field| field.ty.as_ref())
            .any(holds_generic),
        Fields::Named(fields) => fields
            .fields
            .iter()
            .filter_map(|(_, field)| field.ty.as_ref())
            .any(holds_generic),
    }
}

impl Format for RejectsGenerics {
    fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
        Ok(Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, FormatError> {
        if holds_generic(dt) {
            Err(REJECTED.into())
        } else {
            Ok(Cow::Owned(dt.clone()))
        }
    }
}

/// A formatter error in a fragment propagates, exactly as it does from a graph;
/// no exporter swallows it to descend into the children instead.
#[test]
fn formatter_errors_propagate_from_fragments() {
    let assert_reports = |result: Result<String, String>, fragment: &str| {
        let err = result.expect_err(fragment);
        assert!(err.contains(REJECTED), "{fragment}: {err}");
    };

    assert_reports(
        specta_rust::Rust::default()
            .inline(&Types::default(), &generic(), RejectsGenerics)
            .map_err(|err| err.to_string()),
        "rust inline",
    );

    assert_reports(
        specta_java::Java::default()
            .inline(&Types::default(), &generic(), RejectsGenerics)
            .map_err(|err| err.to_string()),
        "java inline",
    );

    for (fragment, result) in [
        (
            "typescript framework inline",
            specta_typescript::Exporter::from(specta_typescript::Typescript::default())
                .framework_runtime(|exporter| {
                    Ok(Cow::Owned(format!(
                        "export type Fragment = {};",
                        exporter.inline(&generic())?
                    )))
                })
                .export(&Types::default(), RejectsGenerics)
                .map_err(|err| err.to_string()),
        ),
        (
            "zod framework inline",
            specta_zod::Zod::default()
                .framework_runtime(|exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&generic())?
                    )))
                })
                .export(&Types::default(), RejectsGenerics)
                .map_err(|err| err.to_string()),
        ),
        (
            "valibot framework inline",
            specta_valibot::Valibot::default()
                .framework_runtime(|exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&generic())?
                    )))
                })
                .export(&Types::default(), RejectsGenerics)
                .map_err(|err| err.to_string()),
        ),
        (
            "effect framework inline",
            specta_effect::Effect::default()
                .framework_runtime(|exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&generic())?
                    )))
                })
                .export(&Types::default(), RejectsGenerics)
                .map_err(|err| err.to_string()),
        ),
    ] {
        assert_reports(result, fragment);
    }
}

/// A format that borrows a replacement list rather than cloning `dt`: a
/// borrowed result that differs is the formatter's result, exactly like a
/// changed owned one, so the fragment walk must not descend into `dt`.
struct BorrowedReplacement {
    replacement: DataType,
}

impl Format for BorrowedReplacement {
    fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
        Ok(Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, FormatError> {
        Ok(match dt {
            DataType::List(_) => Cow::Borrowed(&self.replacement),
            _ => Cow::Borrowed(dt),
        })
    }
}

/// Checks that a borrowed replacement renders as the replacement, not as `dt`.
fn check_borrowed(
    render: impl Fn(DataType, BorrowedReplacement) -> Result<String, String>,
    string: &str,
    int8: &str,
) {
    let rendered = render(
        rewritten(),
        BorrowedReplacement {
            replacement: List::new(Primitive::i8.into()).into(),
        },
    )
    .expect("a borrowed replacement renders");
    let rendered = rendered
        .lines()
        .find(|line| line.contains("ragment"))
        .map_or(rendered.clone(), str::to_owned);

    assert!(
        rendered.contains(int8) && !rendered.contains(string),
        "a borrowed replacement is kept as-is: {rendered}"
    );
}

#[test]
fn rust_inline_borrowed_replacement() {
    check_borrowed(
        |dt, format| {
            specta_rust::Rust::default()
                .inline(&Types::default(), &dt, format)
                .map_err(|err| err.to_string())
        },
        "String",
        "i8",
    );
}

#[test]
fn java_inline_borrowed_replacement() {
    check_borrowed(
        |dt, format| {
            specta_java::Java::default()
                .inline(&Types::default(), &dt, format)
                .map_err(|err| err.to_string())
        },
        "String",
        "Byte",
    );
}

#[test]
fn typescript_framework_inline_borrowed_replacement() {
    check_borrowed(
        |dt, format| {
            specta_typescript::Exporter::from(specta_typescript::Typescript::default())
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "export type Fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), format)
                .map_err(|err| err.to_string())
        },
        "string[]",
        "number[]",
    );
}

#[test]
fn zod_framework_inline_borrowed_replacement() {
    check_borrowed(
        |dt, format| {
            specta_zod::Zod::default()
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), format)
                .map_err(|err| err.to_string())
        },
        r"z.string().refine((value) => !/[\uD800-\uDFFF]/u.test(value))",
        "z.int()",
    );
}

#[test]
fn valibot_framework_inline_borrowed_replacement() {
    check_borrowed(
        |dt, format| {
            specta_valibot::Valibot::default()
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), format)
                .map_err(|err| err.to_string())
        },
        "v.string()",
        "v.number()",
    );
}

#[test]
fn effect_framework_inline_borrowed_replacement() {
    check_borrowed(
        |dt, format| {
            specta_effect::Effect::default()
                .framework_runtime(move |exporter| {
                    Ok(Cow::Owned(format!(
                        "const fragment = {};",
                        exporter.inline(&dt)?
                    )))
                })
                .export(&Types::default(), format)
                .map_err(|err| err.to_string())
        },
        "Schema.String",
        "Schema.Int",
    );
}
