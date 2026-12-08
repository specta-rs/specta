//! Regression tests for flattening an externally tagged enum.
//!
//! serde's `FlatMapSerializer` writes an externally tagged enum's discriminant
//! into the surrounding object for every variant kind, including unit ones:
//! `ExternalUnit::Unit` flattens to `{"Unit":null,...}`, not `"Unit"`. The
//! exported intersection previously used the enum's standalone rendering
//! (`"Unit" | { Newtype: number } | ...`), which no flattened value can satisfy
//! because an object cannot also be the string `"Unit"`.

use serde::{Deserialize, Serialize};
use specta::{Type, Types};
use specta_typescript::Typescript;

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
enum ExternalUnit {
    Unit,
    Newtype(u8),
    Struct { z: u8 },
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct Flattened {
    #[serde(flatten)]
    e: ExternalUnit,
    x: u8,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenedOption {
    #[serde(flatten)]
    e: Option<ExternalUnit>,
    x: u8,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
enum WithOther {
    A,
    #[serde(other)]
    Other,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenedOther {
    #[serde(flatten)]
    e: WithOther,
    x: u8,
}

fn export<T: Type>(format: &dyn specta::Format) -> String {
    Typescript::default()
        .export(&Types::default().register::<T>(), format)
        .expect("typescript export should succeed")
}

#[test]
fn flattened_external_enum_serde_ground_truth() {
    assert_eq!(
        serde_json::to_value(&Flattened {
            e: ExternalUnit::Unit,
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Unit": null, "x": 2 })
    );
    assert_eq!(
        serde_json::to_value(&Flattened {
            e: ExternalUnit::Newtype(1),
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Newtype": 1, "x": 2 })
    );
    assert_eq!(
        serde_json::to_value(&Flattened {
            e: ExternalUnit::Struct { z: 1 },
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Struct": { "z": 1 }, "x": 2 })
    );

    // Every shape round-trips, including the unit variant's `null` payload.
    for value in [
        serde_json::json!({ "Unit": null, "x": 2 }),
        serde_json::json!({ "Newtype": 1, "x": 2 }),
        serde_json::json!({ "Struct": { "z": 1 }, "x": 2 }),
    ] {
        let flattened: Flattened = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(flattened).unwrap(), value);
    }
}

#[test]
fn flattened_external_unit_variant_is_a_map_entry() {
    for format in [
        &specta_serde::Format as &dyn specta::Format,
        &specta_serde::PhasesFormat,
    ] {
        let ts = export::<Flattened>(format);
        assert!(
            ts.contains("{ Unit: null }"),
            "the flattened unit variant must be an object key:\n{ts}"
        );
        assert!(
            ts.contains("Newtype: number") && ts.contains("Struct:"),
            "payload variants remain object entries:\n{ts}"
        );
    }
}

#[test]
fn flattened_optional_external_enum_keeps_both_branches() {
    assert_eq!(
        serde_json::to_value(&FlattenedOption { e: None, x: 2 }).unwrap(),
        serde_json::json!({ "x": 2 })
    );
    assert_eq!(
        serde_json::to_value(&FlattenedOption {
            e: Some(ExternalUnit::Unit),
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Unit": null, "x": 2 })
    );

    let ts = export::<FlattenedOption>(&specta_serde::Format);
    assert!(
        ts.contains("{ Unit: null }") && ts.contains("| {\n\tx: number,\n}"),
        "the absent branch and the map-shaped variants must both be present:\n{ts}"
    );
}

#[test]
fn flattened_external_other_uses_its_concrete_key() {
    // serde rejects unknown variant keys even with `#[serde(other)]` when the
    // enum is flattened, so `Other` is an ordinary map entry.
    assert!(serde_json::from_str::<FlattenedOther>(r#"{"Bogus":null,"x":2}"#).is_err());
    assert_eq!(
        serde_json::to_value(&FlattenedOther {
            e: WithOther::Other,
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Other": null, "x": 2 })
    );

    let ts = export::<FlattenedOther>(&specta_serde::Format);
    assert!(
        ts.contains("{ Other: null }") && ts.contains("{ A: null }"),
        "`other` must not widen a flattened key to any string:\n{ts}"
    );
}

// --- Newtype and `#[serde(transparent)]` wrappers around an externally
// tagged enum are invisible to serde's `FlatMapSerializer`, so the flattened
// value is still the enum's map entries (`{"Unit":null,...}`). The lowering
// only contextualised a direct enum reference; through a wrapper it kept the
// wrapper's standalone rendering (`"Unit" | { Newtype: number }`), which an
// object intersection can never satisfy.

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct WrappedExternal(ExternalUnit);

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct TransparentExternal {
    e: ExternalUnit,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct NestedWrappedExternal(WrappedExternal);

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct OptionalWrappedExternal(Option<ExternalUnit>);

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenedWrapped {
    #[serde(flatten)]
    e: WrappedExternal,
    x: u8,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenedTransparent {
    #[serde(flatten)]
    e: TransparentExternal,
    x: u8,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenedNested {
    #[serde(flatten)]
    e: NestedWrappedExternal,
    x: u8,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenedOptionalWrapped {
    #[serde(flatten)]
    e: OptionalWrappedExternal,
    x: u8,
}

#[test]
fn flattened_wrapped_external_enum_serde_ground_truth() {
    assert_eq!(
        serde_json::to_value(&FlattenedWrapped {
            e: WrappedExternal(ExternalUnit::Unit),
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Unit": null, "x": 2 })
    );
    assert_eq!(
        serde_json::to_value(&FlattenedNested {
            e: NestedWrappedExternal(WrappedExternal(ExternalUnit::Newtype(1))),
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Newtype": 1, "x": 2 })
    );
    assert_eq!(
        serde_json::to_value(&FlattenedTransparent {
            e: TransparentExternal {
                e: ExternalUnit::Struct { z: 1 },
            },
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Struct": { "z": 1 }, "x": 2 })
    );
    assert_eq!(
        serde_json::to_value(&FlattenedOptionalWrapped {
            e: OptionalWrappedExternal(None),
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "x": 2 })
    );
    assert_eq!(
        serde_json::to_value(&FlattenedOptionalWrapped {
            e: OptionalWrappedExternal(Some(ExternalUnit::Unit)),
            x: 2,
        })
        .unwrap(),
        serde_json::json!({ "Unit": null, "x": 2 })
    );
}

#[test]
fn flattened_wrapped_external_enum_uses_map_shapes() {
    for ts in [
        export::<FlattenedWrapped>(&specta_serde::Format),
        export::<FlattenedNested>(&specta_serde::Format),
        export::<FlattenedTransparent>(&specta_serde::Format),
    ] {
        assert!(
            ts.contains("{ Unit: null }") && ts.contains("Newtype: number"),
            "a wrapped external enum flattens as its map entries:\n{ts}"
        );
    }

    let optional = export::<FlattenedOptionalWrapped>(&specta_serde::Format);
    assert!(
        optional.contains("{ Unit: null }") && optional.contains("| {\n\tx: number,\n}"),
        "the wrapped `None` case is a real branch:\n{optional}"
    );
}
