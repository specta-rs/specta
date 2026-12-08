// Regression test: flattening a generic parameter instantiated with an `Option`.
//
// `struct Wrapper<T> { a: u32, #[serde(flatten)] inner: T }` lowers its
// declaration to `{ a: number } & T`. That is right for every non-optional
// `T`, but a reference to `Wrapper<Option<X>>` was rendered as
// `Wrapper<X | null>`, which resolves to
// `({ a: number } & X) | ({ a: number } & null)`. Serde contributes nothing
// for a flattened `None` (`{"a":1}`), so the exported type rejected serde's
// own output. specta-serde now specialises a reference whose flattened generic
// argument is optional into `({ a: number } & X) | { a: number }`, while
// leaving the declaration and non-optional instantiations untouched.

use serde::{Deserialize, Serialize};
use specta::{
    Format as _, Type, Types,
    datatype::{DataType, Reference},
};
use specta_typescript::{Typescript, primitives};

#[derive(Debug, Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct Inner {
    x: i32,
}

#[derive(Debug, Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct Wrapper<T> {
    a: u32,
    #[serde(flatten)]
    inner: T,
}

#[derive(Debug, Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct OptionalWrapper<T> {
    a: u32,
    #[serde(flatten)]
    inner: Option<T>,
}

#[derive(Debug, Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct PlainWrapper<T> {
    #[serde(flatten)]
    inner: T,
}

#[derive(Debug, Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct Nested<T> {
    inner: Wrapper<T>,
}

#[derive(Debug, Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct SplitWrapper<T> {
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(flatten)]
    inner: T,
}

#[derive(Debug, Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct UsesWrapper {
    wrapped: Wrapper<Option<Inner>>,
    optional: OptionalWrapper<Option<Inner>>,
    nested: Nested<Option<Inner>>,
    plain: PlainWrapper<Option<Inner>>,
    list: Vec<Wrapper<Option<Inner>>>,
    split: SplitWrapper<Option<Inner>>,
    non_nullable: Wrapper<Inner>,
}

// --- serde_json evidence, so the exported type is checked against what serde
// actually puts on the wire. ---

#[test]
fn flattened_generic_option_serde_evidence() {
    let none = Wrapper {
        a: 1,
        inner: None::<Inner>,
    };
    assert_eq!(serde_json::to_string(&none).unwrap(), r#"{"a":1}"#);

    let some = Wrapper {
        a: 1,
        inner: Some(Inner { x: 2 }),
    };
    assert_eq!(serde_json::to_string(&some).unwrap(), r#"{"a":1,"x":2}"#);

    let de_none: Wrapper<Option<Inner>> = serde_json::from_str(r#"{"a":1}"#).unwrap();
    assert!(de_none.inner.is_none());

    let de_some: Wrapper<Option<Inner>> = serde_json::from_str(r#"{"a":1,"x":2}"#).unwrap();
    assert_eq!(de_some.inner.unwrap().x, 2);

    // With no other fields, the `None` case is the empty object.
    let plain_none = PlainWrapper {
        inner: None::<Inner>,
    };
    assert_eq!(serde_json::to_string(&plain_none).unwrap(), r#"{}"#);
    let plain_some = PlainWrapper {
        inner: Some(Inner { x: 3 }),
    };
    assert_eq!(serde_json::to_string(&plain_some).unwrap(), r#"{"x":3}"#);
}

#[test]
fn flattened_option_generic_serde_evidence() {
    // `Option<Option<Inner>>` flattens exactly like `Option<Inner>`: both
    // `None` and `Some(None)` contribute nothing.
    let none = OptionalWrapper {
        a: 1,
        inner: None::<Option<Inner>>,
    };
    assert_eq!(serde_json::to_string(&none).unwrap(), r#"{"a":1}"#);

    let some_none = OptionalWrapper {
        a: 1,
        inner: Some(None::<Inner>),
    };
    assert_eq!(serde_json::to_string(&some_none).unwrap(), r#"{"a":1}"#);

    let some_some = OptionalWrapper {
        a: 1,
        inner: Some(Some(Inner { x: 9 })),
    };
    assert_eq!(
        serde_json::to_string(&some_some).unwrap(),
        r#"{"a":1,"x":9}"#
    );
}

// --- Exported TypeScript, checked against the serde evidence above. ---

fn format_export() -> String {
    Typescript::default()
        .export(
            &Types::default().register::<UsesWrapper>(),
            specta_serde::Format,
        )
        .expect("export should succeed")
}

#[test]
fn flattened_generic_option_reference_is_specialised() {
    let rendered = format_export();
    let uses = rendered
        .split_once("export type UsesWrapper = ")
        .expect("UsesWrapper should be exported")
        .1
        .split_once("\n\n")
        .expect("the declaration should terminate")
        .0;

    for expected in [
        // The flattened `T` now contributes `Inner` or nothing, never
        // `null`, so `None` is representable.
        "wrapped: {\n\ta: number,\n} & Inner | {\n\ta: number,\n},",
        // The same holds when the optional argument reaches the flatten
        // through another generic declaration.
        "nested: {\n\t\tinner: {\n\ta: number,\n} & Inner | {\n\ta: number,\n},\n\t},",
        "optional: {\n\ta: number,\n} & Inner | {\n\ta: number,\n},",
        // With no mandatory part the absent branch is the empty object.
        "plain: Inner | Record<string, never>,",
        // A union nested in a list is parenthesised.
        "list: ({\n\ta: number,\n} & Inner | {\n\ta: number,\n})[],",
        "split: {\n\ttag?: string | null,\n} & Inner | {\n\ttag?: string | null,\n},",
    ] {
        assert!(
            uses.contains(expected),
            "expected:\n{expected}\n\ngot:\n{rendered}"
        );
    }

    assert!(
        !rendered.contains("Wrapper<Inner | null>"),
        "the nullable instantiation must not survive as a reference:\n{rendered}"
    );
    // A non-optional instantiation keeps the named reference: the declaration
    // is already its exact shape, so expanding it would only lose the name.
    assert!(uses.contains("non_nullable: Wrapper<Inner>,"));
    assert!(rendered.contains("export type Wrapper<T> = {\n\ta: number,\n} & T;"));
}

#[test]
fn flattened_generic_option_reference_specialises_per_phase() {
    let types = Types::default().register::<UsesWrapper>();
    let phased = Typescript::default()
        .export(&types, specta_serde::PhasesFormat)
        .expect("phased export should succeed");

    let body = |name: &str| {
        phased
            .split_once(&format!("export type {name} = "))
            .expect("the split declaration should be exported")
            .1
            .split_once("\n\n")
            .expect("the declaration should terminate")
            .0
    };

    let serialize = body("UsesWrapper_Serialize");
    let deserialize = body("UsesWrapper_Deserialize");

    // The specialisation uses the referenced twin's phase-specific body, so
    // `skip_serializing_if` still only makes the tag optional on serialize.
    assert!(
        serialize.contains("split: {\n\ttag?: string,\n} & Inner | {\n\ttag?: string,\n},"),
        "serialize should inline the serialize twin:\n{phased}"
    );
    assert!(
        deserialize.contains(
            "split: {\n\ttag?: string | null,\n} & Inner | {\n\ttag?: string | null,\n},"
        ),
        "deserialize should inline the deserialize twin:\n{phased}"
    );
    for name in ["UsesWrapper_Serialize", "UsesWrapper_Deserialize"] {
        let body = body(name);
        assert!(
            !body.contains("SplitWrapper_"),
            "the specialised field must not keep the named reference:\n{phased}"
        );
        assert!(
            body.contains("wrapped: {\n\ta: number,\n} & Inner | {\n\ta: number,\n},"),
            "both phases should specialise the flattened generic:\n{phased}"
        );
    }
}

#[test]
fn flattened_generic_option_fragment_is_specialised() {
    let mut types = Types::default();
    let dt = Wrapper::<Option<Inner>>::definition(&mut types);
    let mapped = specta_serde::Format
        .map_types(&types)
        .expect("map_types should succeed");
    let specialised = specta_serde::Format
        .map_type(&mapped, &dt)
        .expect("map_type should succeed");

    assert!(
        matches!(&*specialised, DataType::Enum(_)),
        "a nullable instantiation should render as its present/absent union: {specialised:?}"
    );
    let rendered =
        primitives::inline(&Typescript::default(), &mapped, &specialised).expect("inline renders");
    assert_eq!(
        rendered, "{\n\ta: number,\n} & Inner | {\n\ta: number,\n}",
        "the fragment renderer must see the specialised shape",
    );

    let mut types = Types::default();
    let dt = Wrapper::<Inner>::definition(&mut types);
    let mapped = specta_serde::Format
        .map_types(&types)
        .expect("map_types should succeed");
    let untouched = specta_serde::Format
        .map_type(&mapped, &dt)
        .expect("map_type should succeed");
    assert!(
        matches!(&*untouched, DataType::Reference(Reference::Named(_))),
        "a non-optional instantiation must keep the named reference: {untouched:?}"
    );
}
