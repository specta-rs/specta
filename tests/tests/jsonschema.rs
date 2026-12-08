use serde::Serialize;
use specta::{Format, Type, Types, datatype::DataType};
use specta_jsonschema::{JsonSchema, SchemaVersion};

/// A no-op formatter for a graph with no serde attributes to apply.
struct NoSerdeAttrs;

impl Format for NoSerdeAttrs {
    fn map_types<'a>(
        &'a self,
        types: &'a Types,
    ) -> Result<std::borrow::Cow<'a, Types>, specta::FormatError> {
        Ok(std::borrow::Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<std::borrow::Cow<'a, DataType>, specta::FormatError> {
        Ok(std::borrow::Cow::Borrowed(dt))
    }
}

#[test]
fn jsonschema_export() {
    let (types, _) = crate::types();
    insta::assert_snapshot!(
        "jsonschema-export-serde",
        JsonSchema::default()
            .export(&types, specta_serde::Format)
            .unwrap()
    );

    let (mut phased, _) = crate::types_phased();
    phased.extend(&types);
    insta::assert_snapshot!(
        "jsonschema-export-serde_phases",
        JsonSchema::default()
            .export(&phased, specta_serde::PhasesFormat)
            .unwrap()
    );
}

// Regression test for https://github.com/specta-rs/specta/issues/491

#[derive(Type, Serialize)]
#[specta(collect = false)]
struct User {
    /// Display name for the user.
    name: String,
    scores: Vec<i32>,
}

#[test]
fn jsonschema_keeps_type_info_typescript_preserves() {
    let types = Types::default().register::<User>();
    let value = JsonSchema::default()
        .export_value(&types, specta_serde::Format)
        .unwrap();

    let defs = value
        .get("$defs")
        .or_else(|| value.get("definitions"))
        .expect("schema should contain a definitions block");
    let user = &defs["User"];

    // 1. Primitives render as concrete schema types, not refs to empty
    //    definitions.
    assert_eq!(user["properties"]["name"]["type"], "string");

    // 2. Generic parameters survive: Vec<i32> keeps its element type.
    assert_eq!(user["properties"]["scores"]["type"], "array");
    assert_eq!(user["properties"]["scores"]["items"]["type"], "integer");

    // 3. Field doc comments are emitted as descriptions.
    let description = user["properties"]["name"]["description"]
        .as_str()
        .expect("field doc comment should become a description");
    assert_eq!(description.trim(), "Display name for the user.");
}

/// A trailing `#[serde(default)]` tuple element is optional on deserialize
/// (serde accepts `[1]`): the deserialize half's array schema must lower
/// `minItems` below the full arity while serialize keeps it exact.
#[derive(Type, Serialize, serde::Deserialize)]
#[specta(collect = false)]
struct JsonTupleDefault(u8, #[serde(default)] u8);

#[test]
fn jsonschema_tuple_default_phases() {
    let rendered = JsonSchema::default()
        .export(
            &Types::default().register::<JsonTupleDefault>(),
            specta_serde::PhasesFormat,
        )
        .expect("JsonSchema should support defaulted tuple elements under PhasesFormat");

    insta::assert_snapshot!("jsonschema-tuple-default-phases", rendered);
}

/// A skip-reduced tuple struct's `ty: None` marker slots (kept so the
/// declared arity survives for other exporters) are OFF-wire: serde emits
/// `[2]` and accepts `[]`/`[2]`. The array schema must be sized over live
/// elements only — one prefix item, `minItems: 0` / `maxItems: 1` on
/// deserialize and `minItems: 1` on serialize — not two.
#[derive(Type, Serialize, serde::Deserialize)]
#[specta(collect = false)]
struct JsonSkipSlotTuple(#[serde(skip)] u8, #[serde(default)] u8);

#[test]
fn jsonschema_skip_slot_tuple_phases() {
    let rendered = JsonSchema::default()
        .export(
            &Types::default().register::<JsonSkipSlotTuple>(),
            specta_serde::PhasesFormat,
        )
        .expect("JsonSchema should support skip-reduced defaulted tuple structs");

    assert!(
        !rendered.contains("\"maxItems\": 2"),
        "the off-wire skipped slot must not count toward the schema size: {rendered}"
    );
    insta::assert_snapshot!("jsonschema-skip-slot-tuple-phases", rendered);
}

/// String formats are opt-in: plain JSON Schema output is unchanged unless
/// the knob is set.
#[test]
fn jsonschema_string_formats_are_opt_in() {
    #[derive(specta::Type)]
    #[specta(collect = false)]
    struct Stamped {
        at: chrono::DateTime<chrono::Utc>,
    }

    let types = specta::Types::default().register::<Stamped>();
    let plain = specta_jsonschema::JsonSchema::default()
        .export_value(&types, specta_serde::Format)
        .expect("plain export");
    assert!(
        plain["$defs"]["Stamped"]["properties"]["at"]
            .get("format")
            .is_none(),
        "formats must not appear unless enabled"
    );

    let formatted = specta_jsonschema::JsonSchema::default()
        .string_formats(true)
        .export_value(&types, specta_serde::Format)
        .expect("formatted export");
    assert_eq!(
        formatted["$defs"]["Stamped"]["properties"]["at"]["format"],
        "date-time"
    );
}

// Regression tests for the P1 defect in https://github.com/specta-rs/specta/issues/590.
//
// `#[serde(deny_unknown_fields)]` used to be discarded at derive time, so JSON
// Schema had no way to honour per-type strictness and instead applied one global
// policy to every object.

/// An ordinary struct must stay permissive in the deserialization-compatible
/// mode, while a `#[serde(deny_unknown_fields)]` struct must stay closed — and
/// the two schemas must no longer be identical.
#[test]
fn jsonschema_deny_unknown_fields_closes_only_marked_objects() {
    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    struct Permissive {
        a: i32,
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(deny_unknown_fields)]
    struct Strict {
        a: i32,
    }

    // Both in one graph, matching a real crate that mixes the two.
    let types = Types::default()
        .register::<Permissive>()
        .register::<Strict>();

    let permissive = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "Permissive")
        .expect("permissive export");
    let strict = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "Strict")
        .expect("strict export");

    let permissive_object = &permissive["$defs"]["Permissive"];
    let strict_object = &strict["$defs"]["Strict"];

    assert!(
        permissive_object.get("additionalProperties").is_none(),
        "an ordinary struct must stay permissive in deserialization-compatible mode: {permissive_object}"
    );
    assert_eq!(
        strict_object["additionalProperties"],
        serde_json::json!(false),
        "a deny-marked struct must stay closed: {strict_object}"
    );
    assert_ne!(
        permissive_object, strict_object,
        "ordinary and deny-marked structs must no longer produce identical schemas"
    );

    let permissive_validator = jsonschema::validator_for(&permissive).expect("valid schema");
    let strict_validator = jsonschema::validator_for(&strict).expect("valid schema");

    // Serde accepts the extra key for `Permissive` and rejects it for `Strict`.
    assert!(permissive_validator.is_valid(&serde_json::json!({ "a": 1, "extra": true })));
    assert!(!strict_validator.is_valid(&serde_json::json!({ "a": 1, "extra": true })));
    assert!(strict_validator.is_valid(&serde_json::json!({ "a": 1 })));
}

/// Serde applies a container's `deny_unknown_fields` to each named-field enum
/// variant payload, and the recorded policy must survive both format phases.
#[test]
fn jsonschema_deny_unknown_fields_applies_to_enum_payloads_in_both_phases() {
    // Internally tagged variants render as one object whose properties are the
    // tag plus the payload fields, so the variant object *is* the payload.
    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "t", deny_unknown_fields)]
    enum StrictEnum {
        V { a: i32 },
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "t")]
    enum OpenEnum {
        V { a: i32 },
    }

    let types = Types::default()
        .register::<StrictEnum>()
        .register::<OpenEnum>();

    let strict = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "StrictEnum")
        .expect("strict enum export");
    let open = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "OpenEnum")
        .expect("open enum export");

    assert_eq!(
        strict["$defs"]["StrictEnum"]["additionalProperties"],
        serde_json::json!(false),
        "a deny-marked enum's variant payload must stay closed: {}",
        strict["$defs"]["StrictEnum"]
    );
    assert!(
        open["$defs"]["OpenEnum"]
            .get("additionalProperties")
            .is_none(),
        "an ordinary enum's variant payload must stay permissive: {}",
        open["$defs"]["OpenEnum"]
    );

    // Both phases must retain the recorded policy (the raw attribute is what
    // `specta-jsonschema` reads), including the split phase types.
    for mapped in [
        specta_serde::Format
            .map_types(&types)
            .expect("unified phase"),
        specta_serde::PhasesFormat
            .map_types(&types)
            .expect("split phases"),
    ] {
        assert!(
            mapped.as_ref().iter_sorted().any(|ndt| {
                matches!(
                    ndt.ty.as_ref(),
                    Some(specta::datatype::DataType::Enum(enm))
                        if enm
                            .attributes
                            .contains_key("serde:container:deny_unknown_fields")
                )
            }),
            "deny_unknown_fields must survive the format phase"
        );
    }
}

/// Serde honours the outer container's `deny_unknown_fields` across a
/// `#[serde(flatten)]`, but ignores the flattened inner struct's own — so only
/// the outer marker may close the merged intersection object.
#[test]
fn jsonschema_flattened_deny_unknown_fields_matches_serde() {
    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    struct OpenInner {
        b: i32,
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(deny_unknown_fields)]
    struct StrictInner {
        b: i32,
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(deny_unknown_fields)]
    struct StrictOuter {
        a: i32,
        #[serde(flatten)]
        inner: OpenInner,
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    struct OpenOuter {
        a: i32,
        #[serde(flatten)]
        inner: StrictInner,
    }

    let types = Types::default()
        .register::<StrictOuter>()
        .register::<OpenOuter>();

    let strict = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "StrictOuter")
        .expect("strict outer export");
    let open = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "OpenOuter")
        .expect("open outer export");

    let strict_outer = &strict["$defs"]["StrictOuter"];
    let open_outer = &open["$defs"]["OpenOuter"];
    assert_eq!(
        strict_outer["additionalProperties"],
        serde_json::json!(false),
        "the outer container's deny must close the flattened object: {strict_outer}"
    );
    assert!(
        open_outer.get("additionalProperties").is_none(),
        "a flattened inner struct's deny must not close the merged object: {open_outer}"
    );

    let strict_validator = jsonschema::validator_for(&strict).expect("valid schema");
    let open_validator = jsonschema::validator_for(&open).expect("valid schema");
    let payload = serde_json::json!({ "a": 1, "b": 2, "extra": true });
    assert!(!strict_validator.is_valid(&payload));
    assert!(open_validator.is_valid(&payload));
}

/// A standalone schema for `base`'s deserialize-phase shape in `format`.
///
/// `PhasesFormat` only splits a type into `_Serialize`/`_Deserialize` variants
/// when its two shapes differ; a symmetric type keeps its original name, so the
/// split name is preferred but not required.
fn deserialize_phase_schema(types: &Types, format: &dyn Format, base: &str) -> serde_json::Value {
    let document = JsonSchema::default()
        .allow_additional_properties(true)
        .export_value(types, format)
        .unwrap_or_else(|err| panic!("export of `{base}` failed: {err}"));
    let defs = document["$defs"].clone();
    let split = format!("{base}_Deserialize");
    let key = if defs.get(&split).is_some() {
        split
    } else {
        base.to_string()
    };
    serde_json::json!({ "$ref": format!("#/$defs/{key}"), "$defs": defs })
}

/// An externally or adjacently tagged variant's *named payload* object must be
/// closed when the enum container carries `deny_unknown_fields` — Serde rejects
/// unknown keys there too. This covers the payload nested inside the wrapper;
/// the wrapper's own top-level keys are covered by
/// `jsonschema_external_wrapper_is_always_strict_but_adjacent_is_not`.
///
/// Asserted against real `serde_json` accept/reject under the
/// deserialization-compatible mode, in both format phases.
#[test]
fn jsonschema_deny_unknown_fields_closes_external_and_adjacent_payloads() {
    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(deny_unknown_fields)]
    enum ExternalDeny {
        V { a: i32 },
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "t", content = "c", deny_unknown_fields)]
    enum AdjacentDeny {
        V { a: i32 },
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    enum ExternalOpen {
        V { a: i32 },
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "t", content = "c")]
    enum AdjacentOpen {
        V { a: i32 },
    }

    let types = Types::default()
        .register::<ExternalDeny>()
        .register::<AdjacentDeny>()
        .register::<ExternalOpen>()
        .register::<AdjacentOpen>();

    let external_extra = serde_json::json!({ "V": { "a": 1, "extra": true } });
    let adjacent_extra = serde_json::json!({ "t": "V", "c": { "a": 1, "extra": true } });

    // Ground truth straight from Serde: the deny-marked payloads reject the
    // unknown key, the ordinary ones accept it.
    assert!(serde_json::from_value::<ExternalDeny>(external_extra.clone()).is_err());
    assert!(serde_json::from_value::<AdjacentDeny>(adjacent_extra.clone()).is_err());
    assert!(serde_json::from_value::<ExternalOpen>(external_extra.clone()).is_ok());
    assert!(serde_json::from_value::<AdjacentOpen>(adjacent_extra.clone()).is_ok());

    for (phase, format) in [
        ("unified", &specta_serde::Format as &dyn Format),
        ("phases", &specta_serde::PhasesFormat as &dyn Format),
    ] {
        for (shape, name, json, closed) in [
            ("external deny", "ExternalDeny", &external_extra, true),
            ("adjacent deny", "AdjacentDeny", &adjacent_extra, true),
            ("external open", "ExternalOpen", &external_extra, false),
            ("adjacent open", "AdjacentOpen", &adjacent_extra, false),
        ] {
            let schema = deserialize_phase_schema(&types, format, name);
            let validator = jsonschema::validator_for(&schema)
                .unwrap_or_else(|err| panic!("{phase}: {shape} schema invalid: {err}"));
            assert_eq!(
                validator.is_valid(json),
                !closed,
                "{phase}: the {shape} schema must {} a payload with an unknown key",
                if closed { "reject" } else { "accept" }
            );
        }
    }

    // Structural check so a regression is obvious without reading the validator
    // result: the deny-marked payload object itself is closed.
    let external = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "ExternalDeny")
        .expect("external export");
    let adjacent = JsonSchema::default()
        .allow_additional_properties(true)
        .export_ref_value(&types, specta_serde::Format, "AdjacentDeny")
        .expect("adjacent export");
    assert_eq!(
        external["$defs"]["ExternalDeny"]["properties"]["V"]["additionalProperties"],
        serde_json::json!(false),
        "external payload must be closed: {}",
        external["$defs"]["ExternalDeny"]
    );
    assert_eq!(
        adjacent["$defs"]["AdjacentDeny"]["properties"]["c"]["additionalProperties"],
        serde_json::json!(false),
        "adjacent payload must be closed: {}",
        adjacent["$defs"]["AdjacentDeny"]
    );
}

/// Serde's external tagging accepts exactly one key, so an externally tagged
/// enum's wrapper must reject a second top-level key even in the
/// deserialization-compatible mode — for deny-marked *and* ordinary enums.
///
/// Adjacent tagging is deliberately left open: Serde accepts extra keys
/// alongside `tag`/`content` unless the container also denies unknown fields.
#[test]
fn jsonschema_external_wrapper_is_always_strict_but_adjacent_is_not() {
    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    enum ExternalOpen {
        V { a: i32 },
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(deny_unknown_fields)]
    enum ExternalDeny {
        V { a: i32 },
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "t", content = "c")]
    enum AdjacentOpen {
        V { a: i32 },
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "t", content = "c", deny_unknown_fields)]
    enum AdjacentDeny {
        V { a: i32 },
    }

    let types = Types::default()
        .register::<ExternalOpen>()
        .register::<ExternalDeny>()
        .register::<AdjacentOpen>()
        .register::<AdjacentDeny>();

    let external_second_key = serde_json::json!({ "V": { "a": 1 }, "W": 1 });
    let adjacent_extra_key = serde_json::json!({ "t": "V", "c": { "a": 1 }, "extra": true });

    // Ground truth from Serde: external tagging rejects the second key with or
    // without `deny_unknown_fields`; adjacent tagging only rejects it when the
    // container denies.
    assert!(serde_json::from_value::<ExternalOpen>(external_second_key.clone()).is_err());
    assert!(serde_json::from_value::<ExternalDeny>(external_second_key.clone()).is_err());
    assert!(serde_json::from_value::<AdjacentOpen>(adjacent_extra_key.clone()).is_ok());
    assert!(serde_json::from_value::<AdjacentDeny>(adjacent_extra_key.clone()).is_err());

    for (phase, format) in [
        ("unified", &specta_serde::Format as &dyn Format),
        ("phases", &specta_serde::PhasesFormat as &dyn Format),
    ] {
        for (shape, name, json, closed) in [
            ("external open", "ExternalOpen", &external_second_key, true),
            ("external deny", "ExternalDeny", &external_second_key, true),
            ("adjacent open", "AdjacentOpen", &adjacent_extra_key, false),
            ("adjacent deny", "AdjacentDeny", &adjacent_extra_key, true),
        ] {
            let schema = deserialize_phase_schema(&types, format, name);
            let validator = jsonschema::validator_for(&schema)
                .unwrap_or_else(|err| panic!("{phase}: {shape} schema invalid: {err}"));
            assert_eq!(
                validator.is_valid(json),
                !closed,
                "{phase}: the {shape} wrapper must {} a second top-level key",
                if closed { "reject" } else { "accept" }
            );
        }
    }
}

/// Two rows of the representation table that need their own coverage:
///
/// - a newtype variant wrapping a named type is **not** closed by the
///   container's `deny_unknown_fields`, because Serde does not propagate it into
///   the inner type's own deserializer;
/// - an inline (anonymous) named struct **is** closed by its own
///   `deny_unknown_fields`.
#[test]
fn jsonschema_newtype_and_inline_payloads_match_serde() {
    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    struct Inner {
        a: i32,
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    #[serde(deny_unknown_fields)]
    enum ExternalNewtypeDeny {
        V(Inner),
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false, inline)]
    #[serde(deny_unknown_fields)]
    struct InlineStrict {
        a: i32,
    }

    #[derive(Type, Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    struct InlineHolder {
        inner: InlineStrict,
    }

    let types = Types::default()
        .register::<ExternalNewtypeDeny>()
        .register::<InlineHolder>();

    let newtype_payload = serde_json::json!({ "V": { "a": 1, "extra": true } });
    let inline_payload = serde_json::json!({ "inner": { "a": 1, "extra": true } });

    // Ground truth from Serde.
    assert!(serde_json::from_value::<ExternalNewtypeDeny>(newtype_payload.clone()).is_ok());
    assert!(serde_json::from_value::<InlineHolder>(inline_payload.clone()).is_err());

    for (phase, format) in [
        ("unified", &specta_serde::Format as &dyn Format),
        ("phases", &specta_serde::PhasesFormat as &dyn Format),
    ] {
        for (shape, name, json, closed) in [
            (
                "external newtype",
                "ExternalNewtypeDeny",
                &newtype_payload,
                false,
            ),
            ("inline struct", "InlineHolder", &inline_payload, true),
        ] {
            let schema = deserialize_phase_schema(&types, format, name);
            let validator = jsonschema::validator_for(&schema)
                .unwrap_or_else(|err| panic!("{phase}: {shape} schema invalid: {err}"));
            assert_eq!(
                validator.is_valid(json),
                !closed,
                "{phase}: the {shape} schema must {} an unknown key, matching Serde",
                if closed { "reject" } else { "accept" }
            );
        }
    }
}

/// Draft 7 ignores every sibling of a top-level reference, including the
/// definitions object the reference points at. A root reference must therefore
/// be expressed through allOf.
#[test]
fn draft7_root_reference_does_not_shadow_its_definitions() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct Draft7Item {
        value: bool,
    }

    let types = Types::default().register::<Draft7Item>();
    let schema = JsonSchema::default()
        .schema_version(SchemaVersion::Draft7)
        .export_ref_value(&types, NoSerdeAttrs, "Draft7Item")
        .expect("draft 7 reference export succeeds");

    assert!(schema.get("$ref").is_none(), "{schema}");
    assert_eq!(
        schema["allOf"][0]["$ref"], "#/definitions/Draft7Item",
        "{schema}"
    );
    assert!(schema["definitions"]["Draft7Item"].is_object(), "{schema}");

    let validator = jsonschema::validator_for(&schema).expect("the document is a valid schema");
    assert!(validator.is_valid(&serde_json::json!({ "value": true })));
}

/// A user component that shares its name with a built-in used inline.
mod inline_builtin {
    use specta::Type;

    #[derive(Type)]
    #[specta(collect = false)]
    pub struct Uuid {
        pub value: u32,
    }
}

#[derive(Type)]
#[specta(collect = false)]
struct HoldsUuid {
    id: uuid::Uuid,
}

/// A body-less declaration is only a definition when a plain `$ref` points at
/// it. Such a declaration still takes part in duplicate-name qualification.
#[test]
fn a_body_less_declaration_reached_by_reference_is_qualified() {
    use specta::datatype::{Field, NamedDataType, Primitive, Struct};

    let mut types = Types::default();

    let mut plain = NamedDataType::new("Foo");
    plain.module_path = "a".into();
    let plain = types.declare(plain);

    let mut component = NamedDataType::new("Foo");
    component.module_path = "b".into();
    component.ty = Some(
        Struct::named()
            .field("value", Field::new(Primitive::u32.into()))
            .build(),
    );
    let component = types.declare(component);

    let mut holder = NamedDataType::new("Holder");
    holder.ty = Some(
        Struct::named()
            .field("plain", Field::new(plain.reference(vec![]).into()))
            .field("component", Field::new(component.reference(vec![]).into()))
            .build(),
    );
    types.declare(holder);

    let value = JsonSchema::default()
        .export_value(&types, NoSerdeAttrs)
        .expect("a body-less declaration reached by a reference must be qualified");
    let definitions = value["$defs"].as_object().expect("definitions");
    assert!(definitions.contains_key("a::Foo"), "{value}");
    assert!(definitions.contains_key("b::Foo"), "{value}");
    assert_eq!(definitions["a::Foo"], serde_json::json!({}));
    assert_eq!(
        definitions["Holder"]["properties"]["plain"]["$ref"],
        "#/$defs/a%3A%3AFoo"
    );
    assert_eq!(
        definitions["Holder"]["properties"]["component"]["$ref"],
        "#/$defs/b%3A%3AFoo"
    );
}

/// A body-less declaration reached only through a generic default is still a
/// definition: the default is substituted into a real `$ref` when its generic
/// renders, so it takes part in duplicate-name qualification.
#[test]
fn a_body_less_declaration_reached_by_a_generic_default_is_qualified() {
    use specta::datatype::{Field, Generic, GenericDefinition, NamedDataType, Primitive, Struct};

    let mut types = Types::default();

    let mut default = NamedDataType::new("X");
    default.module_path = "a".into();
    let default = types.declare(default);

    let mut component = NamedDataType::new("X");
    component.module_path = "b".into();
    component.ty = Some(
        Struct::named()
            .field("value", Field::new(Primitive::u32.into()))
            .build(),
    );
    types.declare(component);

    let parameter = Generic::new("T".into());
    let mut holder = NamedDataType::new("Holder");
    holder.generics = vec![GenericDefinition::new(
        "T".into(),
        Some(default.reference(vec![]).into()),
    )]
    .into();
    holder.ty = Some(
        Struct::named()
            .field("default", Field::new(parameter.into()))
            .build(),
    );
    types.declare(holder);

    let value = JsonSchema::default()
        .export_value(&types, NoSerdeAttrs)
        .expect("a default-only declaration must be qualified");
    let definitions = value["$defs"].as_object().expect("definitions");
    assert!(definitions.contains_key("a::X"), "{value}");
    assert!(definitions.contains_key("b::X"), "{value}");
    assert_eq!(definitions["a::X"], serde_json::json!({}));
    assert_eq!(
        definitions["Holder<a::X>"]["properties"]["default"]["$ref"],
        "#/$defs/a%3A%3AX"
    );
}

/// Two container-inlined declarations share the name `Foo`. They only appear
/// as generic arguments, but a generic argument still names the instantiation
/// (`Wrapper<Foo>`), so both must take part in duplicate-name qualification.
mod inline_generic_a {
    use specta::Type;

    #[derive(Type)]
    #[specta(collect = false, inline)]
    pub struct Foo {
        pub a: u32,
    }
}

mod inline_generic_b {
    use specta::Type;

    #[derive(Type)]
    #[specta(collect = false, inline)]
    pub struct Foo {
        pub b: u32,
    }
}

#[derive(Type)]
#[specta(collect = false)]
struct GenericWrapper<T> {
    value: T,
}

#[derive(Type)]
#[specta(collect = false)]
struct HoldsInlineGenerics {
    a: GenericWrapper<inline_generic_a::Foo>,
    b: GenericWrapper<inline_generic_b::Foo>,
}

#[test]
fn an_inline_declaration_used_as_a_generic_argument_is_qualified() {
    let types = Types::default().register::<HoldsInlineGenerics>();
    let value = JsonSchema::default()
        .export_value(&types, NoSerdeAttrs)
        .expect("two inline generic arguments with the same name must be qualified");
    let definitions = value["$defs"].as_object().expect("definitions");
    for module in ["inline_generic_a", "inline_generic_b"] {
        assert!(
            definitions
                .keys()
                .any(|key| key.starts_with("GenericWrapper<") && key.contains(module)),
            "{module} missing from: {value}"
        );
    }
}

/// The intended side effect of not counting inline-only declarations: a
/// built-in written inline no longer module-qualifies a same-named component.
#[test]
fn an_inline_builtin_does_not_qualify_a_same_named_component() {
    let types = Types::default()
        .register::<HoldsUuid>()
        .register::<inline_builtin::Uuid>();
    insta::assert_snapshot!(
        "jsonschema-inline-builtin-name-collision",
        JsonSchema::default()
            .export(&types, specta_serde::Format)
            .expect("the graph exports")
    );
}

/// A chain of `len` declarations, each referring to the next with a plain
/// `$ref`.
fn reference_chain(len: usize) -> Types {
    use specta::datatype::{Field, NamedDataType, Primitive, Struct};

    let mut types = Types::default();
    let declarations = (0..len)
        .map(|index| types.declare(NamedDataType::new(format!("Chain{index:04}"))))
        .collect::<Vec<_>>();
    for (index, declaration) in declarations.iter().enumerate() {
        let body = match declarations.get(index + 1) {
            Some(next) => Struct::named()
                .field("next", Field::new(next.reference(vec![]).into()))
                .build(),
            None => Struct::named()
                .field("value", Field::new(Primitive::u32.into()))
                .build(),
        };
        types
            .get_mut(declaration)
            .expect("the declaration was just made")
            .ty = Some(body);
    }
    types
}

/// Referenced definitions are rendered from a queue, so a long chain of plain
/// references cannot overflow the Rust stack.
#[test]
fn jsonschema_renders_a_long_reference_chain_without_overflowing() {
    const LEN: usize = 3_000;
    let types = reference_chain(LEN);
    let value = JsonSchema::default()
        .export_value(&types, NoSerdeAttrs)
        .expect("a long reference chain exports");
    let definitions = value["$defs"].as_object().expect("definitions");
    assert_eq!(definitions.len(), LEN);
    assert_eq!(
        definitions["Chain0000"]["properties"]["next"]["$ref"],
        "#/$defs/Chain0001"
    );
    assert_eq!(
        definitions["Chain2999"]["properties"]["value"]["type"],
        "integer"
    );
}

/// A reference to a declaration no collection holds: rendering it reports a
/// dangling reference at the use site.
fn dangling_reference() -> specta::datatype::NamedReference {
    use specta::datatype::NamedDataType;

    let mut scratch = Types::default();
    scratch.declare(NamedDataType::new("Missing"))
}

/// `A { a: Zdeep }`, optionally with a second invalid sibling `B`, and a
/// `Zdeep` whose field dangles.
fn dangling_graph(extra_invalid_sibling: bool) -> Types {
    use specta::datatype::{Field, NamedDataType, Struct};

    let missing = dangling_reference();
    let mut types = Types::default();
    let zdeep = types.declare(NamedDataType::new("Zdeep"));
    let a = types.declare(NamedDataType::new("A"));
    types.get_mut(&a).expect("A").ty = Some(
        Struct::named()
            .field("a", Field::new(zdeep.reference(vec![]).into()))
            .build(),
    );
    if extra_invalid_sibling {
        let b = types.declare(NamedDataType::new("B"));
        types.get_mut(&b).expect("B").ty = Some(
            Struct::named()
                .field("bad", Field::new(missing.reference(vec![]).into()))
                .build(),
        );
    }
    types.get_mut(&zdeep).expect("Zdeep").ty = Some(
        Struct::named()
            .field("bad", Field::new(missing.reference(vec![]).into()))
            .build(),
    );
    types
}

fn first_export_error(types: &Types, version: SchemaVersion) -> String {
    JsonSchema::default()
        .schema_version(version)
        .export_value(types, NoSerdeAttrs)
        .expect_err("the dangling reference must be reported")
        .to_string()
}

fn assert_first_error(types: &Types, expected_path: &str, label: &str) {
    for version in [SchemaVersion::Draft7, SchemaVersion::Draft202012] {
        let path = format!("{}.{}", version.definitions_key(), expected_path);
        let error = first_export_error(types, version);
        assert!(
            error.starts_with(&format!("dangling named reference at {path}:")),
            "{label} ({}): expected {path}, got: {error}",
            version.uri()
        );
    }
}

/// A definition reached before a sibling's failing node reports first, at the
/// path of the *first* reference that reached it.
#[test]
fn a_definition_reached_first_reports_at_its_first_use_site() {
    assert_first_error(&dangling_graph(true), "A.a.bad", "with an invalid sibling");
}

/// Even with a single failure the path is the reference site, not the
/// declaration's own name.
#[test]
fn a_single_error_reports_at_the_referencing_use_site() {
    assert_first_error(&dangling_graph(false), "A.a.bad", "single error");
}

/// The first body that reaches a growing generic instantiation is reported.
/// `A` reaches it through `X`; `B` also reaches it directly. Rendering `B`
/// before `X` would report `$defs.B.g.next.next` instead.
#[test]
fn an_expanding_recursive_generic_reports_the_first_discovery_path() {
    use specta::datatype::{
        Field, Generic, GenericDefinition, List, NamedDataType, Primitive, Struct,
    };

    let mut types = Types::default();
    let parameter = Generic::new("T".into());

    let mut grow = NamedDataType::new("G");
    grow.generics = std::borrow::Cow::Owned(vec![GenericDefinition::new("T".into(), None)]);
    let grow = types.declare(grow);
    let a = types.declare(NamedDataType::new("A"));
    let b = types.declare(NamedDataType::new("B"));
    let x = types.declare(NamedDataType::new("X"));

    let body =
        |field: &'static str, ty: DataType| Struct::named().field(field, Field::new(ty)).build();
    let seed = grow.reference(vec![(parameter.clone(), Primitive::u8.into())]);
    types.get_mut(&x).expect("X").ty = Some(body("g", seed.clone().into()));
    types.get_mut(&b).expect("B").ty = Some(body("g", seed.into()));
    types.get_mut(&a).expect("A").ty = Some(body("x", x.reference(vec![]).into()));
    types.get_mut(&grow).expect("G").ty = Some(body(
        "next",
        grow.reference(vec![(
            parameter.clone(),
            List::new(parameter.into()).into(),
        )])
        .into(),
    ));

    for version in [SchemaVersion::Draft7, SchemaVersion::Draft202012] {
        let error = JsonSchema::default()
            .schema_version(version)
            .export_value(&types, NoSerdeAttrs)
            .expect_err("the instantiation set keeps growing")
            .to_string();
        let path = format!("{}.A.x.g.next.next", version.definitions_key());
        assert!(
            error.starts_with("expanding recursive generic") && error.contains(&path),
            "expected {path}, got: {error}"
        );
    }
}

/// Two declarations whose definition keys collide but whose Rust type paths
/// differ. `dup1` has a unique name, so its key stays bare (`m::a::B`) while
/// its type path is `z::m::a::B`; `dup2` is a `B` qualified by the filler to
/// `m::a::B`.
///
/// `A_P` reaches `dup1` through the earlier sibling `B_S1` and `dup2` directly
/// in `s2`.
fn duplicate_key_graph(declaration_has_body: bool, dangling_in_first: bool) -> Types {
    use specta::datatype::{Field, NamedDataType, Struct};

    let mut types = Types::default();
    let mut dup1 = NamedDataType::new("m::a::B");
    dup1.module_path = "z".into();
    if declaration_has_body {
        dup1.ty = Some(Struct::named().build());
    }
    let dup1 = types.declare(dup1);

    let mut dup2 = NamedDataType::new("B");
    dup2.module_path = "m::a".into();
    if declaration_has_body {
        dup2.ty = Some(Struct::named().build());
    }
    let dup2 = types.declare(dup2);

    // A second `B` makes `dup2`'s key module-qualified. It keys separately.
    let mut filler = NamedDataType::new("B");
    filler.module_path = "elsewhere".into();
    filler.ty = Some(Struct::named().build());
    types.declare(filler);

    let first = types.declare(NamedDataType::new("B_S1"));
    let mut first_body = Struct::named().field("x", Field::new(dup1.reference(vec![]).into()));
    if dangling_in_first {
        first_body = first_body.field(
            "y",
            Field::new(dangling_reference().reference(vec![]).into()),
        );
    }
    types.get_mut(&first).expect("B_S1").ty = Some(first_body.build());

    let parent = types.declare(NamedDataType::new("A_P"));
    types.get_mut(&parent).expect("A_P").ty = Some(
        Struct::named()
            .field("s1", Field::new(first.reference(vec![]).into()))
            .field("s2", Field::new(dup2.reference(vec![]).into()))
            .build(),
    );
    types
}

fn duplicate_key_error(types: &Types) -> String {
    JsonSchema::default()
        .export_value(types, NoSerdeAttrs)
        .expect_err("the two declarations share the definition key m::a::B")
        .to_string()
}

/// The first sibling's subtree registers its key before the later sibling is
/// visited, so the earlier reference is reported first.
#[test]
fn a_duplicate_key_registers_in_depth_first_order() {
    for declaration_has_body in [true, false] {
        let error = duplicate_key_error(&duplicate_key_graph(declaration_has_body, false));
        assert_eq!(
            error, "duplicate JSON Schema definition key 'm::a::B' for 'z::m::a::B' and 'm::a::B'",
            "body: {declaration_has_body}"
        );
    }
}

/// An error later in the earlier sibling's subtree still wins over the duplicate
/// the later sibling would have caused.
#[test]
fn an_earlier_sibling_error_wins_over_a_later_duplicate() {
    assert_first_error(
        &duplicate_key_graph(true, true),
        "A_P.s1.y",
        "duplicate + dangling",
    );
}
