//! Regression tests for a tagged variant's synthesized payload key inheriting
//! the payload field's `optional` flag.
//!
//! `#[serde(default)]` and `skip_deserializing` only affect the payload
//! *value* of a newtype variant; the key that names the variant (external
//! tagging) or the `content` key (adjacent tagging) is still required. The
//! same holds for a declared `Option` payload: it makes the payload nullable,
//! not the key omittable. Before the fix, that flag (and the
//! `specta:nullable` marker re-applied by a second rewrite pass on split
//! types) leaked into the wrapper field, so the exported deserialize shape
//! accepted objects serde rejects.

use serde::{Deserialize, Serialize};
use specta::{Type, Types};
use specta_typescript::Typescript;

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
enum ExternalDefault {
    V(#[serde(default)] u8),
}

/// Forces a phase split with an unrelated one-sided rename so the enum's
/// payload keys are rewritten twice.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
enum ExternalDefaultSplit {
    V(#[serde(default)] u8),
    #[serde(rename(serialize = "W", deserialize = "w"))]
    W,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
enum ExternalOptionSplit {
    V(Option<u8>),
    #[serde(rename(serialize = "W", deserialize = "w"))]
    W,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(tag = "t", content = "c")]
enum AdjacentDefault {
    V(#[serde(default)] u8),
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(tag = "t", content = "c")]
enum AdjacentSkipDeserializing {
    V(#[serde(skip_deserializing)] u8),
    #[serde(rename(serialize = "W", deserialize = "w"))]
    W,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(tag = "t", content = "c")]
enum AdjacentOption {
    V(Option<u8>),
}

fn export<T: Type>(format: &dyn specta::Format) -> String {
    Typescript::default()
        .export(&Types::default().register::<T>(), format)
        .expect("typescript export should succeed")
}

#[test]
fn external_newtype_default_key_is_required() {
    assert_eq!(
        serde_json::to_string(&ExternalDefault::V(1)).unwrap(),
        r#"{"V":1}"#
    );
    assert!(serde_json::from_str::<ExternalDefault>(r#"{"V":1}"#).is_ok());
    assert!(
        serde_json::from_str::<ExternalDefault>("{}").is_err(),
        "serde's `default` applies to the payload value, never to the variant key"
    );

    let unified = export::<ExternalDefault>(&specta_serde::Format);
    assert!(
        unified.contains("{ V: number }") && !unified.contains("V?"),
        "the variant key must stay required:\n{unified}"
    );
}

#[test]
fn external_newtype_default_key_stays_required_when_split() {
    let phases = export::<ExternalDefaultSplit>(&specta_serde::PhasesFormat);

    for half in [
        "ExternalDefaultSplit_Serialize",
        "ExternalDefaultSplit_Deserialize",
    ] {
        let line = phases
            .lines()
            .find(|line| line.contains(&format!("{half} =")))
            .unwrap_or_else(|| panic!("missing {half}:\n{phases}"));
        assert!(
            line.contains("{ V: number }") && !line.contains("V?"),
            "`{half}` must keep the variant key required:\n{phases}"
        );
    }
}

#[test]
fn external_newtype_option_key_stays_required_when_split() {
    assert!(
        serde_json::from_str::<ExternalOptionSplit>("{}").is_err(),
        "an `Option` payload makes the value nullable, not the key optional"
    );

    let phases = export::<ExternalOptionSplit>(&specta_serde::PhasesFormat);
    let deserialize = phases
        .lines()
        .find(|line| line.contains("ExternalOptionSplit_Deserialize ="))
        .expect("deserialize half must be exported");

    assert!(
        deserialize.contains("{ V: number | null }") && !deserialize.contains("V?"),
        "the split deserialize half must keep the key required:\n{phases}"
    );
}

#[test]
fn adjacent_newtype_default_content_is_required() {
    assert_eq!(
        serde_json::to_string(&AdjacentDefault::V(1)).unwrap(),
        r#"{"t":"V","c":1}"#
    );
    assert!(serde_json::from_str::<AdjacentDefault>(r#"{"t":"V","c":1}"#).is_ok());
    assert!(
        serde_json::from_str::<AdjacentDefault>(r#"{"t":"V"}"#).is_err(),
        "serde's `default` applies to the payload value, never to the `content` key"
    );

    for format in [
        &specta_serde::Format as &dyn specta::Format,
        &specta_serde::PhasesFormat,
    ] {
        let ts = export::<AdjacentDefault>(format);
        for line in ts.lines().filter(|line| line.contains("AdjacentDefault")) {
            assert!(
                line.contains("c: number") && !line.contains("c?:"),
                "the `content` key must stay required:\n{ts}"
            );
        }
    }
}

#[test]
fn adjacent_skip_deserializing_content_is_required_null() {
    assert!(
        serde_json::from_str::<AdjacentSkipDeserializing>(r#"{"t":"V"}"#).is_err(),
        "a missing `content` is rejected for a skipped non-`Option` payload"
    );
    assert!(serde_json::from_str::<AdjacentSkipDeserializing>(r#"{"t":"V","c":null}"#).is_ok());

    let phases = export::<AdjacentSkipDeserializing>(&specta_serde::PhasesFormat);
    let deserialize = phases
        .lines()
        .find(|line| line.contains("AdjacentSkipDeserializing_Deserialize ="))
        .expect("deserialize half must be exported");

    assert!(
        deserialize.contains(r#"{ t: "V"; c: null }"#),
        "the deserialize shape must require `content: null`:\n{phases}"
    );
}

#[test]
fn adjacent_option_content_stays_optional() {
    assert!(
        serde_json::from_str::<AdjacentOption>(r#"{"t":"V"}"#).is_ok(),
        "serde's `missing_field` accepts an omitted `Option` `content`"
    );

    let unified = export::<AdjacentOption>(&specta_serde::Format);
    assert!(
        unified.contains("c?: number | null"),
        "the `Option` payload keeps `content` optional:\n{unified}"
    );

    let phases = export::<AdjacentOption>(&specta_serde::PhasesFormat);
    let serialize = phases
        .lines()
        .find(|line| line.contains("AdjacentOption_Serialize ="))
        .expect("serialize half must be exported");
    assert!(
        serialize.contains("c: number | null") && !serialize.contains("c?:"),
        "the serializer always writes `content`:\n{phases}"
    );
}
