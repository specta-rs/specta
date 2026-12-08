use std::{
    borrow::Cow,
    collections::HashMap,
    iter,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

use specta::{
    Format, Type, Types,
    datatype::{DataType, Fields, NamedDataType, Primitive, Reference},
};
use specta_typescript::{
    ErrorTraceFrame, Exporter, Layout, Typescript, primitives, semantic::Configuration,
};
use tempfile::TempDir;

use crate::fs_to_string;

const BIGINT_DOCS_URL: &str =
    "https://docs.rs/specta-typescript/latest/specta_typescript/struct.Error.html#bigint-forbidden";

fn typescript_types() -> (Types, Vec<(&'static str, DataType)>) {
    let mut types = Types::default();
    let mut dts = Vec::new();

    register!(types, dts;
        specta_typescript::Any,
        specta_typescript::Any<String>,
        specta_typescript::Unknown,
        specta_typescript::Unknown<String>,
        specta_typescript::Never,
        specta_typescript::Never<String>,
        specta_typescript::Number,
        specta_typescript::Number<i128>,
        specta_typescript::BigInt,
        specta_typescript::BigInt<i128>,
    );
    let _ = <HashMap<specta_typescript::Any, ()> as Type>::definition(&mut types);

    (types, dts)
}

pub type PhaseCollection = (
    &'static str,
    Box<dyn Format>,
    Vec<(&'static str, DataType)>,
    Types,
);

struct IdentityFormat;

impl Format for IdentityFormat {
    fn map_types(&'_ self, types: &Types) -> Result<Cow<'_, Types>, specta::FormatError> {
        Ok(Cow::Owned(types.clone()))
    }

    fn map_type(
        &'_ self,
        _: &Types,
        dt: &DataType,
    ) -> Result<Cow<'_, DataType>, specta::FormatError> {
        Ok(Cow::Owned(dt.clone()))
    }
}

pub fn phase_collections() -> Vec<PhaseCollection> {
    let (types, dts) = {
        let (mut types, mut dts) = crate::types();
        let (types2, dts2) = typescript_types();
        types.extend(&types2);
        dts.extend(dts2);
        (types, dts)
    };
    let (phased_types, phased_dts) = {
        let (mut types2, mut dts2) = crate::types_phased();
        types2.extend(&types);
        dts2.extend(dts.iter().cloned());
        (types2, dts2)
    };

    vec![
        ("raw", Box::new(IdentityFormat), dts.clone(), types.clone()),
        ("serde", Box::new(specta_serde::Format), dts, types),
        (
            "serde_phases",
            Box::new(specta_serde::PhasesFormat),
            phased_dts,
            phased_types,
        ),
    ]
}

#[test]
fn typescript_export() {
    for (mode, format, _, types) in phase_collections() {
        insta::assert_snapshot!(
            format!("ts-export-{mode}"),
            Typescript::default().export(&types, format).unwrap()
        );
    }
}

#[test]
fn typescript_with_raw_exports_runtime() {
    let exported = Typescript::default()
        .with_raw("export const queryClient = {};")
        .export(&Types::default(), IdentityFormat)
        .unwrap();

    assert!(exported.contains("export const queryClient = {};"));
}

#[test]
fn typescript_with_raw_exports_multiple_runtime_snippets() {
    let exported = Typescript::default()
        .with_raw("export const queryClient = {};")
        .with_raw("export const queryOptions = {};")
        .export(&Types::default(), IdentityFormat)
        .unwrap();

    assert!(exported.contains("export const queryClient = {};\nexport const queryOptions = {};"));
}

#[test]
fn typescript_with_raw_exports_with_framework_runtime() {
    let exported = Exporter::from(Typescript::default().with_raw("export const queryClient = {};"))
        .framework_runtime(|_| Ok(Cow::Borrowed("export const invoke = {};")))
        .export(&Types::default(), IdentityFormat)
        .unwrap();

    assert!(exported.contains("export const invoke = {};\nexport const queryClient = {};"));
}

#[test]
fn framework_runtime_can_reference_composites_without_inlining() {
    // https://github.com/specta-rs/tauri-specta/issues/228
    #[derive(Type)]
    #[specta(collect = false)]
    struct Thing {
        value: String,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct Wrapper<T> {
        value: T,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct ExplicitlyInline {
        #[specta(inline)]
        thing: Thing,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct Recursive {
        child: Option<Box<Recursive>>,
    }

    let mut types = Types::default();
    let thing = Thing::definition(&mut types);
    let optional = Option::<Thing>::definition(&mut types);
    let list = Vec::<Thing>::definition(&mut types);
    let map = HashMap::<String, Thing>::definition(&mut types);
    let tuple = <(Thing, Thing)>::definition(&mut types);
    let intersection = DataType::Intersection(vec![thing.clone(), thing.clone()]);
    let generic = Wrapper::<Thing>::definition(&mut types);
    let recursive = Option::<Recursive>::definition(&mut types);
    let explicitly_inline = ExplicitlyInline::definition(&mut types);
    let explicitly_inline = match explicitly_inline {
        DataType::Reference(Reference::Named(reference)) => {
            types.get(&reference).unwrap().ty.clone().unwrap()
        }
        _ => panic!("expected named reference"),
    };
    let legacy_inline_optional =
        primitives::inline(&Typescript::default(), &types, &optional).unwrap();

    let output = Exporter::from(Typescript::default())
        .framework_runtime(move |ctx| {
            Ok(Cow::Owned(
                [
                    ("thing", &thing),
                    ("optional", &optional),
                    ("list", &list),
                    ("map", &map),
                    ("tuple", &tuple),
                    ("intersection", &intersection),
                    ("generic", &generic),
                    ("recursive", &recursive),
                    ("explicitly_inline", &explicitly_inline),
                ]
                .into_iter()
                .map(|(name, dt)| Ok(format!("{name}: {}", ctx.reference(dt)?)))
                .collect::<Result<Vec<_>, specta_typescript::Error>>()?
                .join("\n"),
            ))
        })
        .export(&types, specta_serde::Format)
        .unwrap();

    assert!(output.contains("thing: Thing"));
    assert!(output.contains("optional: Thing | null"));
    assert!(output.contains("list: Thing[]"));
    assert!(output.contains("map: { [key in string]: Thing }"));
    assert!(output.contains("tuple: [Thing, Thing]"));
    assert!(output.contains("intersection: Thing & Thing"));
    assert!(output.contains("generic: Wrapper<Thing>"));
    assert!(output.contains("recursive: Recursive | null"));
    assert!(
        output.contains("explicitly_inline: {\n\tthing: {\n\t\tvalue: string,\n\t},\n}"),
        "{output}"
    );

    assert_eq!(legacy_inline_optional, "{\n\tvalue: string,\n} | null");
}

#[test]
fn framework_runtime_reference_tracks_nested_references_for_files_layout() {
    // https://github.com/specta-rs/tauri-specta/issues/228
    #[derive(Type)]
    #[specta(collect = false)]
    struct Thing {
        value: String,
    }

    let mut types = Types::default();
    let optional = Option::<Thing>::definition(&mut types);
    let temp = Path::new(env!("CARGO_MANIFEST_DIR")).join(".temp");
    std::fs::create_dir_all(&temp).unwrap();
    let temp = TempDir::new_in(temp).unwrap();

    Exporter::from(Typescript::default().layout(Layout::Files))
        .framework_runtime(move |ctx| {
            Ok(Cow::Owned(format!(
                "export type Runtime = {};",
                ctx.reference(&optional)?
            )))
        })
        .export_to(temp.path(), &types, specta_serde::Format)
        .unwrap();

    let output = fs_to_string(temp.path()).unwrap();
    assert!(
        output.contains("import type * as test$typescript"),
        "{output}"
    );
    assert!(
        output.contains("export type Runtime = test$typescript.Thing | null;"),
        "{output}"
    );
}

#[test]
fn typescript_with_raw_exports_to_files_layout() {
    let temp = Path::new(env!("CARGO_MANIFEST_DIR")).join(".temp");
    std::fs::create_dir_all(&temp).unwrap();
    let temp = TempDir::new_in(temp).unwrap();

    Typescript::default()
        .layout(Layout::Files)
        .with_raw("export const queryClient = {};")
        .export_to(temp.path(), &Types::default(), IdentityFormat)
        .unwrap();

    let exported = std::fs::read_to_string(temp.path().join("index.ts")).unwrap();
    assert!(exported.contains("export const queryClient = {};"));
}

#[test]
fn jsdoc_with_raw_exports_runtime() {
    let exported = specta_typescript::JSDoc::default()
        .with_raw("export const queryClient = {};")
        .export(&Types::default(), IdentityFormat)
        .unwrap();

    assert!(exported.contains("export const queryClient = {};"));
}

#[test]
fn typescript_export_serde_errors() {
    fn assert_serde_error<T: Type>(failures: &mut Vec<String>, name: &str, expected_error: &str) {
        fn assert_expected_error(
            failures: &mut Vec<String>,
            name: &str,
            mode: &str,
            stage: &str,
            expected_error: &str,
            err: impl std::fmt::Display,
        ) {
            let err = err.to_string();
            if !err.contains(expected_error) {
                failures.push(format!(
                    "{name} ({mode}) [{stage}]: expected error containing '{expected_error}', got '{err}'"
                ));
            }
        }

        let mut types = Types::default();
        let dt = T::definition(&mut types);

        for (mode, format) in [
            ("serde", Box::new(specta_serde::Format) as Box<dyn Format>),
            ("serde_phases", Box::new(specta_serde::PhasesFormat)),
        ] {
            match Typescript::default().export(&types, format) {
                Ok(_) => failures.push(format!(
                    "{name} ({mode}) [export]: expected error containing '{expected_error}', but export succeeded"
                )),
                Err(err) => {
                    assert_expected_error(failures, name, mode, "export", expected_error, err)
                }
            }
        }
    }

    fn assert_serde_export_ok<T: Type>(failures: &mut Vec<String>, name: &str) {
        let mut types = Types::default();
        let dt = T::definition(&mut types);

        for (mode, format) in [
            ("serde", Box::new(specta_serde::Format) as Box<dyn Format>),
            ("serde_phases", Box::new(specta_serde::PhasesFormat)),
        ] {
            let result = format
                .map_types(&types)
                .and_then(|mapped| format.map_type(&mapped, &dt).map(drop));
            if let Err(err) = result {
                failures.push(format!(
                    "{name} ({mode}) [format]: expected export to succeed, got '{err}'"
                ));
            }
        }
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum InternallyTaggedB {
        A(String),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum InternallyTaggedC {
        A(Vec<String>),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum InternallyTaggedG {
        A(InternallyTaggedGInner),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(untagged)]
    enum InternallyTaggedGInner {
        A(String),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum InternallyTaggedI {
        A(InternallyTaggedIInner),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(transparent)]
    struct InternallyTaggedIInner(String);

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "a")]
    enum TaggedEnumOfEmptyTupleStruct {
        A(EmptyTupleStruct),
        B(EmptyTupleStruct),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    struct EmptyTupleStruct();

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    enum SkipOnlyVariantExternallyTagged {
        #[serde(skip)]
        A(String),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "t")]
    enum SkipOnlyVariantInternallyTagged {
        #[serde(skip)]
        A(String),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "t", content = "c")]
    enum SkipOnlyVariantAdjacentlyTagged {
        #[serde(skip)]
        A(String),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(untagged)]
    enum SkipOnlyVariantUntagged {
        #[serde(skip)]
        A(String),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    struct RegularStruct {
        a: String,
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    enum Variants {
        A(String),
        B(i32),
        C(u8),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(transparent)]
    struct MaybeValidKey<T>(T);

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(transparent)]
    struct InvalidMaybeValidKey(HashMap<MaybeValidKey<()>, ()>);

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(transparent)]
    struct InvalidMaybeValidKeyNested(HashMap<MaybeValidKey<MaybeValidKey<()>>, ()>);

    #[derive(Type)]
    #[specta(transparent, collect = false)]
    struct RecursiveMapKeyTrick(RecursiveMapKey);

    #[derive(Type)]
    #[specta(collect = false)]
    struct RecursiveMapKey {
        demo: HashMap<RecursiveMapKeyTrick, String>,
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum InternallyTaggedBoxedStruct {
        // Regression test for https://github.com/specta-rs/specta/issues/482
        // `Box<T>` is transparent to serde, so this must validate like `T`.
        A(Box<InternallyTaggedBoxedStructPayload>),
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    struct InternallyTaggedBoxedStructPayload {
        message: String,
    }

    let mut failures = Vec::new();

    assert_serde_export_ok::<InternallyTaggedBoxedStruct>(
        &mut failures,
        "InternallyTaggedBoxedStruct",
    );

    // Serde Error: "cannot serialize tagged newtype variant InternallyTaggedB::A containing a string"
    assert_serde_error::<InternallyTaggedB>(
        &mut failures,
        "InternallyTaggedB",
        "Invalid internally tagged enum",
    );
    // Serde Error: "cannot serialize tagged newtype variant InternallyTaggedC::A containing a sequence"
    assert_serde_error::<InternallyTaggedC>(
        &mut failures,
        "InternallyTaggedC",
        "Invalid internally tagged enum",
    );
    // Serde Error: "cannot serialize tagged newtype variant InternallyTaggedG::A containing a string"
    assert_serde_error::<InternallyTaggedG>(
        &mut failures,
        "InternallyTaggedG",
        "Invalid internally tagged enum",
    );
    // Serde Error: "cannot serialize tagged newtype variant InternallyTaggedI::A containing a string"
    assert_serde_error::<InternallyTaggedI>(
        &mut failures,
        "InternallyTaggedI",
        "Invalid internally tagged enum",
    );

    // Serde Error: "cannot serialize tagged newtype variant TaggedEnumOfEmptyTupleStruct::A containing a tuple struct"
    assert_serde_error::<TaggedEnumOfEmptyTupleStruct>(
        &mut failures,
        "TaggedEnumOfEmptyTupleStruct",
        "Invalid internally tagged enum",
    );
    // Serde Error: "the enum variant SkipOnlyVariantExternallyTagged::A cannot be serialized"
    assert_serde_error::<SkipOnlyVariantExternallyTagged>(
        &mut failures,
        "SkipOnlyVariantExternallyTagged",
        "Invalid usage of #[serde(skip)]",
    );
    // Serde Error: "the enum variant SkipOnlyVariantInternallyTagged::A cannot be serialized"
    assert_serde_error::<SkipOnlyVariantInternallyTagged>(
        &mut failures,
        "SkipOnlyVariantInternallyTagged",
        "Invalid usage of #[serde(skip)]",
    );
    // Serde Error: "the enum variant SkipOnlyVariantAdjacentlyTagged::A cannot be serialized"
    assert_serde_error::<SkipOnlyVariantAdjacentlyTagged>(
        &mut failures,
        "SkipOnlyVariantAdjacentlyTagged",
        "Invalid usage of #[serde(skip)]",
    );
    // Serde Error: "the enum variant SkipOnlyVariantUntagged::A cannot be serialized"
    assert_serde_error::<SkipOnlyVariantUntagged>(
        &mut failures,
        "SkipOnlyVariantUntagged",
        "Invalid usage of #[serde(skip)]",
    );

    // These need to be named data types so they are exported by `Typescript::export`
    {
        #[derive(Type)]
        #[specta(collect = false)]
        pub struct A(HashMap<(), ()>);

        assert_serde_error::<A>(
            &mut failures,
            "A(HashMap<() /* `null` */, ()>)",
            "tuple keys are not supported by serde_json map key serialization",
        );
    }
    {
        #[derive(Type)]
        #[specta(collect = false)]
        pub struct B(HashMap<RegularStruct, ()>);

        assert_serde_error::<B>(
            &mut failures,
            "B(HashMap<RegularStruct, ()>)",
            "struct keys must serialize as a newtype struct to be valid serde_json map keys",
        );
    }
    {
        #[derive(Type)]
        #[specta(collect = false)]
        pub struct C(HashMap<Variants, ()>);

        assert_serde_error::<C>(
            &mut failures,
            "C(HashMap<Variants, ()>)",
            "enum key variant 'A' serializes as a struct variant, which serde_json rejects",
        );
    }
    assert_serde_error::<InvalidMaybeValidKey>(
        &mut failures,
        "InvalidMaybeValidKey",
        "tuple keys are not supported by serde_json map key serialization",
    );
    assert_serde_error::<InvalidMaybeValidKeyNested>(
        &mut failures,
        "InvalidMaybeValidKeyNested",
        "tuple keys are not supported by serde_json map key serialization",
    );

    assert_serde_error::<RecursiveMapKey>(
        &mut failures,
        "RecursiveMapKey",
        "struct keys must serialize as a newtype struct to be valid serde_json map keys",
    );

    assert!(
        failures.is_empty(),
        "Unexpected TypeScript serde export behavior:\n{}",
        failures.join("\n")
    );
}

#[test]
fn typescript_export_bigint_errors() {
    fn assert_bigint_error<T: Type>(failures: &mut Vec<String>, name: &str) {
        let ts = Typescript::default();
        let mut types = Types::default();
        let dt = T::definition(&mut types);

        match primitives::inline(&ts, &types, &dt) {
            Ok(ty) => failures.push(format!(
                "{name} [inline]: expected BigInt error, but export succeeded with '{ty}'"
            )),
            Err(err)
                if err
                    .to_string()
                    .contains("forbids exporting BigInt-style types") => {}
            Err(err) => failures.push(format!("{name} [inline]: unexpected error '{err}'")),
        }

        if types.is_empty() {
            return;
        }

        match ts.export(&types, specta_serde::Format) {
            Ok(output) => failures.push(format!(
                "{name} [export]: expected BigInt error, but export succeeded with '{output}'"
            )),
            Err(err)
                if err
                    .to_string()
                    .contains("forbids exporting BigInt-style types") => {}
            Err(err) => failures.push(format!("{name} [export]: unexpected error '{err}'")),
        }
    }

    fn assert_inline_bigint_error<T: Type>(failures: &mut Vec<String>, name: &str) {
        let ts = Typescript::default();
        let mut types = Types::default();
        let dt = T::definition(&mut types);

        match primitives::inline(&ts, &types, &dt) {
            Ok(ty) => failures.push(format!(
                "{name} [inline]: expected BigInt error, but export succeeded with '{ty}'"
            )),
            Err(err)
                if err
                    .to_string()
                    .contains("forbids exporting BigInt-style types") => {}
            Err(err) => failures.push(format!("{name} [inline]: unexpected error '{err}'")),
        }
    }

    macro_rules! for_bigint_types {
        (T -> $s:expr) => {{
            for_bigint_types!(usize, isize, i64, u64, i128, u128; $s);
        }};
        ($($i:ty),+; $s:expr) => {{
            $({
                type T = $i;
                $s(stringify!($i));
            })*
        }};
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct StructWithSystemTime {
        // https://github.com/specta-rs/specta/issues/77
        #[specta(inline)]
        value: SystemTime,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct StructWithDuration {
        // https://github.com/specta-rs/specta/issues/77
        #[specta(inline)]
        value: Duration,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct StructWithBigInt {
        a: i128,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct StructWithStructWithBigInt {
        #[specta(inline)]
        abc: StructWithBigInt,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct StructWithStructWithStructWithBigInt {
        #[specta(inline)]
        field1: StructWithStructWithBigInt,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct StructWithOptionWithStructWithBigInt {
        #[specta(inline)]
        optional_field: Option<StructWithBigInt>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    enum EnumWithStructWithStructWithBigInt {
        #[specta(inline)]
        A(StructWithStructWithBigInt),
    }

    #[derive(Type)]
    #[specta(collect = false)]
    enum EnumWithInlineStructWithBigInt {
        #[specta(inline)]
        B { a: i128 },
    }

    let mut failures = Vec::new();

    for_bigint_types!(T -> |name| {
        assert_bigint_error::<T>(&mut failures, name);
    });

    for (name, assert) in [
        (
            "StructWithSystemTime",
            assert_bigint_error::<StructWithSystemTime> as fn(&mut Vec<String>, &str),
        ),
        (
            "StructWithDuration",
            assert_bigint_error::<StructWithDuration> as fn(&mut Vec<String>, &str),
        ),
        (
            "StructWithBigInt",
            assert_bigint_error::<StructWithBigInt> as fn(&mut Vec<String>, &str),
        ),
        (
            "StructWithStructWithBigInt",
            assert_bigint_error::<StructWithStructWithBigInt> as fn(&mut Vec<String>, &str),
        ),
        (
            "StructWithStructWithStructWithBigInt",
            assert_bigint_error::<StructWithStructWithStructWithBigInt>
                as fn(&mut Vec<String>, &str),
        ),
        (
            "StructWithOptionWithStructWithBigInt",
            assert_bigint_error::<StructWithOptionWithStructWithBigInt>
                as fn(&mut Vec<String>, &str),
        ),
        (
            "EnumWithStructWithStructWithBigInt",
            assert_bigint_error::<EnumWithStructWithStructWithBigInt> as fn(&mut Vec<String>, &str),
        ),
        (
            "EnumWithInlineStructWithBigInt",
            assert_bigint_error::<EnumWithInlineStructWithBigInt> as fn(&mut Vec<String>, &str),
        ),
    ] {
        assert(&mut failures, name);
    }

    assert_inline_bigint_error::<SystemTime>(&mut failures, "SystemTime");
    assert_inline_bigint_error::<Duration>(&mut failures, "Duration");

    assert!(
        failures.is_empty(),
        "Unexpected TypeScript BigInt export behavior:\n{}",
        failures.join("\n")
    );
}

#[test]
fn typescript_errors_include_named_datatype_and_inline_trace() {
    let regular_outer_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    struct RegularOuter {
        value: i128,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct InlineInner {
        value: i128,
    }

    let inline_outer_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    struct InlineOuter {
        #[specta(inline)]
        inner: InlineInner,
    }

    let ts = Typescript::default();
    let mut types = Types::default();
    let dt = RegularOuter::definition(&mut types);
    let ndt = match dt {
        DataType::Reference(Reference::Named(r)) => types.get(&r).unwrap().to_owned(),
        _ => panic!("expected named reference"),
    };
    let err = primitives::export(&ts, &types, [ndt].iter(), "").unwrap_err();
    assert_eq!(
        err.named_datatype().map(|dt| dt.name.as_ref()),
        Some("RegularOuter")
    );
    assert!(err.trace().is_empty());
    assert_eq!(
        err.to_string(),
        format!(
            "Attempted to export \"test::typescript::RegularOuter.value\" but Specta forbids exporting BigInt-style types (usize, isize, i64, u64, i128, u128) to avoid precision loss. See {BIGINT_DOCS_URL} for a full explanation.\nRust type: test::typescript::RegularOuter at {}:{}:{}",
            file!(),
            regular_outer_line,
            14
        )
    );

    let mut types = Types::default();
    let dt = InlineOuter::definition(&mut types);
    let ndt = match dt {
        DataType::Reference(Reference::Named(r)) => types.get(&r).unwrap().to_owned(),
        _ => panic!("expected named reference"),
    };
    let err = primitives::export(&ts, &types, [ndt].iter(), "").unwrap_err();
    assert_eq!(
        err.named_datatype().map(|dt| dt.name.as_ref()),
        Some("InlineOuter")
    );
    assert_eq!(err.trace().len(), 1);

    match &err.trace()[0] {
        ErrorTraceFrame::Inlined {
            named_datatype,
            path,
        } => {
            assert_eq!(
                named_datatype.as_deref().map(|dt| dt.name.as_ref()),
                Some("InlineInner")
            );
            assert_eq!(path, "test::typescript::InlineOuter.inner");
        }
        _ => panic!("expected inline trace frame"),
    }
    assert_eq!(
        err.to_string(),
        format!(
            "Attempted to export \"test::typescript::InlineOuter.inner.value\" but Specta forbids exporting BigInt-style types (usize, isize, i64, u64, i128, u128) to avoid precision loss. See {BIGINT_DOCS_URL} for a full explanation.\nRust type: test::typescript::InlineOuter at {}:{}:{}\nWhile inlining:\n  test::typescript::InlineOuter.inner -> test::typescript::InlineInner",
            file!(),
            inline_outer_line,
            14
        )
    );
}

#[test]
fn typescript_errors_include_enum_variant_paths() {
    let named_variant_enum_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    enum EnumWithNamedVariantBigInt {
        Variant { value: i128 },
    }

    let tuple_variant_enum_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    enum EnumWithTupleVariantBigInt {
        Variant(i128),
    }

    let ts = Typescript::default();

    let types = Types::default().register::<EnumWithNamedVariantBigInt>();
    let err = ts.export(&types, specta_serde::Format).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Attempted to export \"test::typescript::EnumWithNamedVariantBigInt.Variant.value\" but Specta forbids exporting BigInt-style types (usize, isize, i64, u64, i128, u128) to avoid precision loss. See {BIGINT_DOCS_URL} for a full explanation.\nRust type: test::typescript::EnumWithNamedVariantBigInt at {}:{}:{}",
            file!(),
            named_variant_enum_line,
            14
        )
    );

    let types = Types::default().register::<EnumWithTupleVariantBigInt>();
    let err = ts.export(&types, specta_serde::Format).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Attempted to export \"test::typescript::EnumWithTupleVariantBigInt.Variant.0\" but Specta forbids exporting BigInt-style types (usize, isize, i64, u64, i128, u128) to avoid precision loss. See {BIGINT_DOCS_URL} for a full explanation.\nRust type: test::typescript::EnumWithTupleVariantBigInt at {}:{}:{}",
            file!(),
            tuple_variant_enum_line,
            14
        )
    );
}

#[test]
fn typescript_errors_include_recursive_inline_error() {
    let recursive_inline_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    struct RecursiveInlineContainer {
        #[specta(inline)]
        child: Vec<RecursiveInlineContainer>,
    }

    let err = Typescript::default()
        .export(
            &Types::default().register::<RecursiveInlineContainer>(),
            specta_serde::Format,
        )
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Found infinitely recursive inline named reference NamedReference {{ id: i:test::typescript::RecursiveInlineContainer, inner: Recursive(test::typescript::RecursiveInlineContainer -> std::vec::Vec<test::typescript::RecursiveInlineContainer> -> test::typescript::RecursiveInlineContainer) }} at \"test::typescript::RecursiveInlineContainer.child.child\". Recursive inline types cannot be expanded because they would produce an infinite Typescript type.\nInline cycle:\n  test::typescript::RecursiveInlineContainer -> std::vec::Vec<test::typescript::RecursiveInlineContainer> -> test::typescript::RecursiveInlineContainer\nRust type: test::typescript::RecursiveInlineContainer at {}:{}:{}\nWhile inlining:\n  test::typescript::RecursiveInlineContainer.child -> std::vec::Vec\n  test::typescript::RecursiveInlineContainer.child -> test::typescript::RecursiveInlineContainer\n  test::typescript::RecursiveInlineContainer.child.child -> std::vec::Vec",
            file!(),
            recursive_inline_line,
            14
        )
    );

    let mut dt = DataType::Primitive(specta::datatype::Primitive::str);
    for _ in 0..25 {
        dt = DataType::Nullable(Box::new(dt));
    }

    let err = primitives::inline(&Typescript::default(), &Types::default(), &dt).unwrap_err();

    assert_eq!(
        err.to_string(),
        "Type recursion limit exceeded while expanding the provided inline type. Recursive inline types cannot be expanded because they would produce an infinite Typescript type."
    );
}

#[test]
fn typescript_errors_include_recursive_inline_generic_cycle() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct UserId(String);

    let node_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    struct Node<T> {
        #[specta(inline)]
        children: Vec<Node<T>>,
        value: T,
    }

    let container_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    struct GenericCycleContainer {
        #[specta(inline)]
        node: Node<UserId>,
    }

    let err = Typescript::default()
        .export(
            &Types::default().register::<GenericCycleContainer>(),
            specta_serde::Format,
        )
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Found infinitely recursive inline named reference NamedReference {{ id: i:test::typescript::Node, inner: Recursive(test::typescript::Node<test::typescript::UserId> -> std::vec::Vec<test::typescript::Node<test::typescript::UserId>> -> test::typescript::Node<test::typescript::UserId>) }} at \"test::typescript::GenericCycleContainer.node.children\". Recursive inline types cannot be expanded because they would produce an infinite Typescript type.\nInline cycle:\n  test::typescript::Node<test::typescript::UserId> -> std::vec::Vec<test::typescript::Node<test::typescript::UserId>> -> test::typescript::Node<test::typescript::UserId>\nRust type: test::typescript::GenericCycleContainer at {}:{}:{}\nWhile inlining:\n  test::typescript::GenericCycleContainer.node -> test::typescript::Node\n  test::typescript::GenericCycleContainer.node.children -> std::vec::Vec",
            file!(),
            container_line,
            14
        )
    );
    let _ = node_line;
}

#[test]
fn typescript_errors_use_specific_invalid_shape_messages() {
    use std::borrow::Cow;

    let anonymous_enum_line = line!() + 1;
    let mut anonymous_enum = specta::datatype::Enum::default();
    anonymous_enum.variants.push((
        Cow::Borrowed(""),
        specta::datatype::Variant::named()
            .field(
                "value",
                specta::datatype::Field::new(DataType::Primitive(specta::datatype::Primitive::str)),
            )
            .build(),
    ));

    let mut types = Types::default();
    let ndt = {
        let mut ndt = specta::datatype::NamedDataType::new("AnonymousVariantContainer");
        ndt.ty = Some(DataType::Enum(anonymous_enum));
        types.declare(ndt)
    };

    let err = primitives::export(
        &Typescript::default(),
        &types,
        [types.get(&ndt).expect("registered")].into_iter(),
        "",
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Attempted to export \"tests::tests::typescript::AnonymousVariantContainer.\" but anonymous named-field enum variants cannot be exported to Typescript. Try giving the variant a name or changing the enum representation.\nRust type: tests::tests::typescript::AnonymousVariantContainer at {}:{}:{}",
            file!(),
            anonymous_enum_line + 13,
            23
        )
    );

    let empty_name_line = line!() + 1;
    let mut types = Types::default();
    let ndt = {
        let mut ndt = specta::datatype::NamedDataType::new("");
        ndt.ty = Some(DataType::Primitive(specta::datatype::Primitive::str));
        types.declare(ndt)
    };

    let err = primitives::export(
        &Typescript::default(),
        &types,
        [types.get(&ndt).expect("registered")].into_iter(),
        "",
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Attempted to export \"tests::tests::typescript::\" but was unable to because the Typescript type name is empty. Try renaming it or using `#[specta(rename = \"new name\")]`\nRust type: tests::tests::typescript:: at {}:{}:{}",
            file!(),
            empty_name_line + 2,
            23
        )
    );
}

#[test]
fn typescript_errors_include_unsupported_opaque_path() {
    #[derive(Hash, PartialEq, Eq)]
    struct UnsupportedOpaque;

    let opaque_line = line!() + 1;
    let mut types = Types::default();
    let ndt = {
        let mut ndt = specta::datatype::NamedDataType::new("OpaqueContainer");
        ndt.ty = Some(
            specta::datatype::Struct::named()
                .field(
                    "field",
                    specta::datatype::Field::new(Reference::opaque(UnsupportedOpaque).into()),
                )
                .build(),
        );
        types.declare(ndt)
    };

    let err = primitives::export(
        &Typescript::default(),
        &types,
        [types.get(&ndt).expect("registered")].into_iter(),
        "",
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Found unsupported opaque reference 'test::typescript::typescript_errors_include_unsupported_opaque_path::UnsupportedOpaque' at \"tests::tests::typescript::OpaqueContainer.field\". It is not supported by the Typescript exporter.\nRust type: tests::tests::typescript::OpaqueContainer at {}:{}:{}",
            file!(),
            opaque_line + 2,
            23
        )
    );
}

#[test]
fn typescript_errors_include_dangling_reference_path() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct MissingDependency {
        value: String,
    }

    let container_line = line!() + 1;
    #[derive(Type)]
    #[specta(collect = false)]
    struct DanglingContainer {
        field: MissingDependency,
    }

    let mut source_types = Types::default();
    let dt = DanglingContainer::definition(&mut source_types);
    let ndt = match dt {
        DataType::Reference(Reference::Named(r)) => source_types.get(&r).unwrap().to_owned(),
        _ => panic!("expected named reference"),
    };

    let err = primitives::export(
        &Typescript::default(),
        &Types::default(),
        [&ndt].into_iter(),
        "",
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Found dangling named reference NamedReference {{ id: i:test::typescript::MissingDependency, inner: Reference {{ generics: [] }} }} at \"test::typescript::DanglingContainer.field\". The referenced type is missing from the resolved type collection.\nRust type: test::typescript::DanglingContainer at {}:{}:{}",
            file!(),
            container_line,
            14
        )
    );
}

#[test]
fn typescript_export_to() {
    let temp = Path::new(env!("CARGO_MANIFEST_DIR")).join(".temp");
    std::fs::create_dir_all(&temp).unwrap();
    let temp = TempDir::new_in(temp).unwrap();

    for layout in [
        Layout::Files,
        Layout::FlatFile,
        Layout::ModulePrefixedName,
        Layout::Namespaces,
    ] {
        for (mode, format, _, types) in phase_collections() {
            let name = format!(
                "ts-export-to-{}-{}",
                layout.to_string().to_lowercase(),
                mode
            );
            let output = {
                let path = temp.path().join(&name);
                Typescript::default()
                    .layout(layout)
                    .export_to(&path, &types, format)
                    .unwrap();
                fs_to_string(&path).map_err(|err| err.to_string())
            }
            .unwrap();

            insta::assert_snapshot!(name, output);
        }
    }

    temp.close().unwrap();

    // TODO: Assert layouts error out with `export` method
    // TODO: Assert it errors if given the path to a file
}

#[test]
fn module_path_segments_are_normalised_for_identifiers() {
    // `module_path!()` keeps the `r#` of raw identifiers, which is not a
    // TypeScript identifier. Namespace declarations, import aliases and
    // module-prefixed names used to embed it verbatim (or reject the name).
    mod r#enum {
        use super::*;

        #[derive(Type)]
        #[specta(collect = false)]
        pub struct Inner {
            pub a: String,
        }
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct UsesRawModule {
        inner: r#enum::Inner,
    }

    let types = Types::default().register::<UsesRawModule>();

    let prefixed = Typescript::default()
        .layout(Layout::ModulePrefixedName)
        .export(&types, specta_serde::Format)
        .unwrap();
    assert!(!prefixed.contains("r#"), "{prefixed}");
    assert!(prefixed.contains("_enum_Inner"), "{prefixed}");

    let namespaced = Typescript::default()
        .layout(Layout::Namespaces)
        .export(&types, specta_serde::Format)
        .unwrap();
    assert!(!namespaced.contains("r#"), "{namespaced}");
    assert!(namespaced.contains("namespace $enum {"), "{namespaced}");
    assert!(
        namespaced.contains("$s$.test.typescript.$enum.Inner"),
        "{namespaced}"
    );

    let temp = Path::new(env!("CARGO_MANIFEST_DIR")).join(".temp");
    std::fs::create_dir_all(&temp).unwrap();
    let temp = TempDir::new_in(temp).unwrap();
    let path = temp.path().join("files");
    Typescript::default()
        .layout(Layout::Files)
        .export_to(&path, &types, specta_serde::Format)
        .unwrap();
    let files = fs_to_string(&path).unwrap();
    // File import aliases keep the raw bytes (escaped to an identifier) so the
    // zod/valibot exporters can rewrite them consistently.
    assert!(files.contains("as $test$typescript$r_enum from"), "{files}");
    assert!(files.contains("$test$typescript$r_enum.Inner"), "{files}");
    temp.close().unwrap();
}

#[test]
fn namespaces_reject_duplicate_reexport_names() {
    // A root type and a root module may share a name; TypeScript merges the
    // declarations, but the two `export import Foo = $s$.Foo;` re-exports
    // are a duplicate identifier (TS2300).
    let mut types = Types::default();

    let mut root_type = NamedDataType::new("Foo");
    root_type.module_path = "".into();
    root_type.ty = Some(Primitive::str.into());
    types.declare(root_type);

    let mut module_type = NamedDataType::new("Bar");
    module_type.module_path = "Foo".into();
    module_type.ty = Some(Primitive::i32.into());
    types.declare(module_type);

    let error = Typescript::default()
        .layout(Layout::Namespaces)
        .export(&types, specta_serde::Format)
        .expect_err("duplicate re-exports must be rejected")
        .to_string();
    assert!(
        error.contains("multiple items exported as \"Foo\""),
        "{error}"
    );
}

#[test]
fn files_layout_escapes_a_top_level_index_module() {
    // The root `index.ts` holds the root types and framework runtime. A Rust
    // module named `index` used to write its file to the same path, and was
    // then silently overwritten by the root file, leaving its references
    // dangling.
    use specta::datatype::Struct;

    let mut types = Types::default();
    let mut inner = NamedDataType::new("Inner");
    inner.module_path = "index".into();
    inner.ty = Some(
        Struct::named()
            .field("a", DataType::Primitive(Primitive::str))
            .build(),
    );
    let inner = types.declare(inner);

    let mut root = NamedDataType::new("Root");
    root.module_path = "".into();
    root.ty = Some(
        Struct::named()
            .field("inner", DataType::Reference(Reference::Named(inner)))
            .build(),
    );
    types.declare(root);

    let temp = Path::new(env!("CARGO_MANIFEST_DIR")).join(".temp");
    std::fs::create_dir_all(&temp).unwrap();
    let temp = TempDir::new_in(temp).unwrap();
    let path = temp.path().join("files");
    Typescript::default()
        .layout(Layout::Files)
        .export_to(&path, &types, specta_serde::Format)
        .unwrap();
    let files = fs_to_string(&path).unwrap();

    assert!(files.contains("$index.ts ("), "{files}");
    assert!(
        files.contains("import type * as index from \"./$index\";"),
        "{files}"
    );
    assert!(files.contains("inner: index.Inner"), "{files}");
    temp.close().unwrap();
}

#[test]
fn typescript_module_prefixed_root_has_no_empty_prefix() {
    let mut types = Types::default();
    {
        let mut ndt = NamedDataType::new("RootType");
        ndt.module_path = "".into();
        ndt.ty = Some(Primitive::str.into());
        types.declare(ndt)
    };

    let rendered = Typescript::default()
        .layout(Layout::ModulePrefixedName)
        .export(&types, specta_serde::Format)
        .unwrap();
    assert!(rendered.contains("export type RootType = string"));
    assert!(!rendered.contains("export type _RootType"));
}

// `specta_serde`'s `map_type` runs its mapping before checking whether the
// datatype is a registered declaration, so it also maps bodies that
// `map_types` already formatted. It must keep returning them unchanged.
#[test]
fn map_type_returns_formatted_declaration_bodies_unchanged() {
    for (mode, format, _, types) in phase_collections()
        .into_iter()
        .filter(|(mode, ..)| *mode != "raw")
    {
        let mapped = format.map_types(&types).unwrap();
        for ndt in mapped.iter_unsorted() {
            let Some(ty) = &ndt.ty else { continue };
            let result = format
                .map_type(&mapped, ty)
                .unwrap_or_else(|err| panic!("{mode}: {} failed to map: {err}", ndt.name));
            assert_eq!(result.as_ref(), ty, "{mode}: {}", ndt.name);
        }
    }
}

#[test]
fn primitives_export() {
    for (mode, format, dts, types) in phase_collections() {
        let types = format.map_types(&types).unwrap().into_owned();

        let output = dts
            .iter()
            .filter_map(|(name, dt)| {
                let mut ndt = match dt {
                    DataType::Reference(Reference::Named(r)) => types.get(r).unwrap().to_owned(),
                    _ => return None,
                };

                if let Some(ty) = &mut ndt.ty {
                    *ty = format.map_type(&types, ty).unwrap().into_owned();
                }

                Some(
                    primitives::export(&Typescript::default(), &types, [ndt].iter(), "")
                        .map(|ty| format!("{name}: {ty}")),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|exports| exports.join("\n"))
            .unwrap();

        insta::assert_snapshot!(format!("export-{mode}"), output);
    }
}

#[test]
fn primitives_export_many() {
    for (mode, format, dts, types) in phase_collections() {
        let types = format.map_types(&types).unwrap().into_owned();

        let output = primitives::export(
            &Typescript::default(),
            &types,
            dts.iter()
                .filter_map(|(_, ty)| match ty {
                    DataType::Reference(Reference::Named(r)) => types.get(r).cloned(),
                    _ => None,
                })
                .map(|mut ndt| {
                    if let Some(ty) = &mut ndt.ty {
                        *ty = format.map_type(&types, ty).unwrap().into_owned();
                    }
                    ndt
                })
                .collect::<Vec<_>>()
                .iter(),
            "",
        )
        .unwrap();

        insta::assert_snapshot!(format!("export-many-{mode}"), output);
    }
}

#[test]
fn primitives_reference() {
    for (mode, format, dts, types) in phase_collections() {
        let types = format.map_types(&types).unwrap().into_owned();

        let output = dts
            .iter()
            .filter_map(|(name, dt)| {
                let dt = format.map_type(&types, dt).unwrap().into_owned();

                let reference = match dt {
                    DataType::Reference(reference) => reference.clone(),
                    _ => return None,
                };

                Some(
                    primitives::reference(
                        &Typescript::default(),
                        &types,
                        &DataType::Reference(reference),
                    )
                    .map(|ty| format!("{name}: {ty}")),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|exports| exports.join("\n"))
            .unwrap();

        insta::assert_snapshot!(format!("reference-{mode}"), output);
    }
}

#[test]
fn primitives_inline() {
    for (mode, format, dts, types) in phase_collections() {
        let types = format.map_types(&types).unwrap().into_owned();

        let output = dts
            .iter()
            .map(|(name, dt)| {
                let dt = format.map_type(&types, dt).unwrap().into_owned();

                primitives::inline(&Typescript::default(), &types, &dt)
                    .map(|ty| format!("{name}: {ty}"))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|exports| exports.join("\n"))
            .unwrap();

        insta::assert_snapshot!(format!("inline-{mode}"), output);
    }
}

#[test]
fn reserved_names() {
    {
        let line = line!() + 1;
        #[derive(Type)]
        #[specta(collect = false)]
        #[allow(non_camel_case_types)]
        pub struct r#enum {
            a: String,
        }

        let mut types = Types::default();
        let ndt = match r#enum::definition(&mut types) {
            DataType::Reference(Reference::Named(r)) => types.get(&r).unwrap(),
            _ => panic!("Failed to get reference"),
        };
        assert_eq!(
            primitives::export(&Typescript::default(), &types, iter::once(ndt), "")
                .unwrap_err()
                .to_string(),
            format!(
                "Attempted to export \"test::typescript::enum\" but was unable to due to name \"enum\" conflicting with a reserved keyword in Typescript. Try renaming it or using `#[specta(rename = \"new name\")]`\nRust type: test::typescript::enum at {}:{}:{}",
                file!(),
                line,
                18
            )
        );
    }

    {
        let line = line!() + 1;
        #[derive(Type)]
        #[specta(collect = false)]
        #[allow(non_camel_case_types)]
        pub struct r#enum(String);

        let mut types = Types::default();
        let ndt = match r#enum::definition(&mut types) {
            DataType::Reference(Reference::Named(r)) => types.get(&r).unwrap(),
            _ => panic!("Failed to get reference"),
        };
        assert_eq!(
            primitives::export(&Typescript::default(), &types, iter::once(ndt), "")
                .unwrap_err()
                .to_string(),
            format!(
                "Attempted to export \"test::typescript::enum\" but was unable to due to name \"enum\" conflicting with a reserved keyword in Typescript. Try renaming it or using `#[specta(rename = \"new name\")]`\nRust type: test::typescript::enum at {}:{}:{}",
                file!(),
                line,
                18
            )
        );
    }

    {
        // Typescript reserved type name
        let line = line!() + 1;
        #[derive(Type)]
        #[specta(collect = false)]
        #[allow(non_camel_case_types)]
        pub enum r#enum {
            A(String),
        }

        let mut types = Types::default();
        let ndt = match r#enum::definition(&mut types) {
            DataType::Reference(Reference::Named(r)) => types.get(&r).unwrap(),
            _ => panic!("Failed to get reference"),
        };
        assert_eq!(
            primitives::export(&Typescript::default(), &types, iter::once(ndt), "")
                .unwrap_err()
                .to_string(),
            format!(
                "Attempted to export \"test::typescript::enum\" but was unable to due to name \"enum\" conflicting with a reserved keyword in Typescript. Try renaming it or using `#[specta(rename = \"new name\")]`\nRust type: test::typescript::enum at {}:{}:{}",
                file!(),
                line,
                18
            )
        );
    }
}

#[test]
fn typescript_keywords_and_helper_globals_are_reserved_names() {
    // TypeScript rejects a type alias named with one of its type keywords
    // (TS2457), and a type alias shadowing a helper global the renderer emits
    // bare (`Record<string, never>`, `Exclude<string, ...>`) breaks the
    // declarations that use it. Both used to export silently.
    macro_rules! assert_forbidden {
        ($($name:literal),* $(,)?) => {
            $({
                #[derive(Type, serde::Serialize)]
                #[specta(collect = false)]
                #[serde(rename = $name)]
                struct Renamed {
                    value: String,
                }

                let types = Types::default().register::<Renamed>();
                let error = Typescript::default()
                    .export(&types, specta_serde::Format)
                    .expect_err(concat!("name ", $name, " must be rejected"))
                    .to_string();
                assert!(
                    error.contains("conflicting with a reserved keyword")
                        && error.contains(&format!("{:?}", $name)),
                    "unexpected error for {:?}: {error}",
                    $name
                );
            })*
        };
    }

    assert_forbidden!(
        "await",
        "bigint",
        "never",
        "object",
        "undefined",
        "unknown",
        "Exclude",
        "Record",
    );
}

// #[test]
// fn duplicate_ty_name() {
//     mod one {
//         use super::*;

//         #[derive(Type)]
//         #[specta(collect = false)]
//         pub struct One {
//             pub a: String,
//         }
//     }

//     #[derive(Type)]
//     #[specta(collect = false)]
//     pub struct One {
//         pub one: one::One,
//     }

//     assert!(
//         Typescript::default()
//             .export(&Types::default().register::<Demo>())
//             .is_err_and(|err| err
//                 .to_string()
//                 .starts_with("Detected multiple types with the same name:"))
//     );
// }

// TODO
//
// Break out testing of `specta_typescript` types from all languages (just jsdoc & typescript)
// Make a `typescript` folder for extra testing on the Typescript exporter
//
// Testing different combos of feature flags + external impls. Can we come up with a proper multi-binary system for this???
//
// BigInt checks
//
// Test frameworks API's. Eg. prelude and runtime for each layout.
// Test framework references and code replacing
// Test `Any`, etc for this and JSDoc
//
// TODO: For core:
// Testing Specta macros in many basic cases.
// Test `borrow`, `skip` and other Specta attributes
// Testing all Serde features in the AST layer???
// Test that the macro attribute lowering system works.
//
// Tests for framework primitives (prelude, runtime, runtime imports, etc)
// Tauri `Channel` tests

#[test]
fn internally_tagged_enum_with_content_variants_renders_correctly() {
    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    struct ItcInner {
        field: String,
    }

    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum InternallyTaggedWithContent {
        A {
            #[serde(flatten)]
            inner: ItcInner,
        },
        B {
            #[serde(flatten)]
            inner: ItcInner,
        },
        #[serde(other)]
        Unknown,
    }

    let mut types = Types::default();
    let _ = <ItcInner as Type>::definition(&mut types);
    let _ = <InternallyTaggedWithContent as Type>::definition(&mut types);

    let output = Typescript::default()
        .export(&types, &specta_serde::PhasesFormat)
        .unwrap();

    // Wire format produced by serde at runtime is `{ "type": "A", ...flattened_inner }`
    // (internally-tagged: tag at top level alongside the variant payload).
    // The TS bindings must describe that shape -- not the externally-tagged
    // `{ "A": payload } & { "B"?: never; ... }` shape that rc.25 regressed to
    // when the enum had a `#[serde(other)]` variant.
    assert!(
        !output.contains("A?: never") && !output.contains("B?: never"),
        "rc.25 regression: variants wrapped in externally-tagged shape with `?: never` exclusions. Output:\n{output}"
    );
    assert!(
        output.contains(r#"type: "A""#) && output.contains(r#"type: "B""#),
        "expected `type: \"A\"` and `type: \"B\"` literals as tag discriminators. Output:\n{output}"
    );
    // The `inner` field is `#[serde(flatten)]`, so on the wire the inner
    // struct's fields appear at the top level of the variant -- the TS
    // shape must be `({ type: "A" } & ItcInner)`, never
    // `{ type: "A"; inner: ItcInner }`.
    assert!(
        !output.contains("inner:"),
        "rc.25 regression: `#[serde(flatten)]` ignored on struct-variant fields in internally-tagged enums; the inner type is being kept under an `inner:` key instead of merged. Output:\n{output}"
    );
}

/// Map keys are rendered through a dedicated key path, because JSON object
/// property names and TypeScript mapped-type keys are stricter than values.
///
/// Regression coverage for https://github.com/specta-rs/specta/issues/594.
#[test]
fn typescript_map_keys_render_as_valid_property_keys() {
    #[derive(Type)]
    #[specta(collect = false)]
    #[specta(transparent)]
    struct MaybeValidKey<T>(T);

    #[derive(Type)]
    #[specta(collect = false)]
    struct FloatKeyMap {
        floats: HashMap<f32, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct IntegerKeyMap {
        integers: HashMap<i32, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct BoolKeyMap {
        booleans: HashMap<bool, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct GenericKeyMap<K> {
        generic: HashMap<K, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct NamedWrapperKeyMap {
        named_wrapper: HashMap<MaybeValidKey<String>, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct GenericWrapperKeyMap<K> {
        generic_wrapper: HashMap<MaybeValidKey<K>, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct NestedKeyMap {
        nested: HashMap<String, HashMap<f32, String>>,
    }

    let types = Types::default()
        .register::<MaybeValidKey<String>>()
        .register::<FloatKeyMap>()
        .register::<IntegerKeyMap>()
        .register::<BoolKeyMap>()
        .register::<GenericKeyMap<String>>()
        .register::<NamedWrapperKeyMap>()
        .register::<GenericWrapperKeyMap<String>>()
        .register::<NestedKeyMap>();

    let output = Typescript::default()
        .export(&types, specta_serde::Format)
        .unwrap();

    // A float value renders `number | null`, which is not assignable to
    // `PropertyKey`. The key drops the `null` branch.
    assert!(
        output.contains("floats: { [key in number]: string }"),
        "float map keys must render as a key-safe `number`:\n{output}"
    );
    // Integer keys keep their existing `number` rendering.
    assert!(
        output.contains("integers: { [key in number]: string }"),
        "integer map keys must keep rendering as `number`:\n{output}"
    );
    // Boolean keys keep their stringified literal rendering and `Partial<>`.
    assert!(
        output.contains(r#"booleans: Partial<{ [key in "true" | "false"]: string }>"#),
        "boolean map keys must keep their stringified literal rendering:\n{output}"
    );
    // A bare type parameter is not constrained to `PropertyKey`, so it is
    // intersected locally to keep the mapped type valid. This does not
    // prevent collapse for a non-key instantiation: `GenericKeyMap<boolean>`
    // yields `boolean & PropertyKey` == `never`, i.e. an empty map.
    assert!(
        output.contains("generic: { [key in K & PropertyKey]: string }"),
        "generic map keys must be constrained to `PropertyKey`:\n{output}"
    );
    // A concrete named wrapper is already a valid key, so it keeps its name.
    assert!(
        output.contains("named_wrapper: { [key in MaybeValidKey<string>]: string }"),
        "concrete named wrapper keys must keep their name:\n{output}"
    );
    // A generic wrapper over a type parameter is constrained locally too.
    assert!(
        output.contains("generic_wrapper: { [key in MaybeValidKey<K> & PropertyKey]: string }"),
        "generic wrapper map keys must be constrained to `PropertyKey`:\n{output}"
    );
    // Nested maps route the inner key through the key path as well.
    assert!(
        output.contains("nested: { [key in string]: { [key in number]: string } }"),
        "nested map keys must render key-safely at every level:\n{output}"
    );
    assert!(
        !output.contains("number | null]") && !output.contains("[key in K]"),
        "map keys must never render an invalid `PropertyKey`:\n{output}"
    );
}

/// `enable_lossless_bigints()` / `enable_lossless_floats()` must not rewrite
/// map keys: JSON object property names are strings, so wide-integer keys
/// render as lexical string keys and float keys as key-safe `number`, and
/// export succeeds.
///
/// Regression coverage for https://github.com/specta-rs/specta/issues/594.
#[test]
fn typescript_lossless_map_keys_stay_key_safe() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct DirectWideKey {
        map: HashMap<u64, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct DirectFloatKey {
        map: HashMap<f64, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct WideId(u64);

    #[derive(Type)]
    #[specta(collect = false)]
    struct NamedWideKey {
        map: HashMap<WideId, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct InlineWideId(u64);

    #[derive(Type)]
    #[specta(collect = false)]
    struct InlineWideKey {
        #[specta(inline)]
        map: HashMap<InlineWideId, String>,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct WideWrapper<T>(T);

    #[derive(Type)]
    #[specta(collect = false)]
    struct GenericWideKey {
        map: HashMap<WideWrapper<u64>, String>,
    }

    let types = Types::default()
        .register::<DirectWideKey>()
        .register::<DirectFloatKey>()
        .register::<WideId>()
        .register::<NamedWideKey>()
        .register::<InlineWideId>()
        .register::<InlineWideKey>()
        .register::<WideWrapper<u64>>()
        .register::<GenericWideKey>();
    let types = Configuration::empty()
        .enable_lossless_bigints()
        .enable_lossless_floats()
        .apply_types(&types)
        .into_owned();

    let output = Typescript::default()
        .export(&types, specta_serde::Format)
        .expect("lossless BigInt map keys must export");

    // The key is a JSON object property name, so it renders as a lexical
    // string even though the value position remaps to `bigint`.
    assert!(
        output.contains("map: { [key in string]: string }"),
        "lossless BigInt map keys must render as string keys:\n{output}"
    );
    assert!(
        !output.contains("[key in bigint]"),
        "a lossless BigInt map key must never render as `bigint`:\n{output}"
    );
    // Float keys drop the value-shaped `number | null` branch even under
    // `enable_lossless_floats`.
    assert!(
        output.contains("map: { [key in number]: string }"),
        "lossless float map keys must render as key-safe `number`:\n{output}"
    );
    assert!(
        !output.contains("number | null]"),
        "a float map key must never render `number | null`:\n{output}"
    );
    // The wide integer still remaps to `bigint` in value positions.
    assert!(
        output.contains("export type WideId = bigint;"),
        "wide integer values must keep remapping to `bigint`:\n{output}"
    );
}

/// `PropertyKey` and `Partial` are emitted bare by map-key rendering, so a user
/// type with one of those names would shadow the built-in and silently produce
/// invalid TypeScript. They are reserved like any other keyword, so the export
/// fails loudly instead of emitting a broken mapped key.
///
/// Regression coverage for https://github.com/specta-rs/specta/issues/594.
#[test]
fn map_key_helper_names_are_reserved() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct PropertyKey {
        value: String,
    }

    let mut types = Types::default();
    let ndt = match PropertyKey::definition(&mut types) {
        DataType::Reference(Reference::Named(r)) => types.get(&r).unwrap(),
        _ => panic!("expected named reference"),
    };
    let err = primitives::export(&Typescript::default(), &types, iter::once(ndt), "")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("reserved keyword") && err.contains("PropertyKey"),
        "a user type named `PropertyKey` must be rejected so it cannot shadow the built-in:\n{err}"
    );

    // Renaming it keeps the same shape exportable, and a generic map key still
    // references the built-in `PropertyKey` rather than the user type.
    #[derive(Type, serde::Serialize)]
    #[specta(collect = false)]
    #[serde(rename = "PropertyKeyModel")]
    struct RenamedPropertyKey {
        value: String,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct UsesGenericMapKey<K> {
        map: HashMap<K, String>,
    }

    let output = Typescript::default()
        .export(
            &Types::default()
                .register::<RenamedPropertyKey>()
                .register::<UsesGenericMapKey<String>>(),
            specta_serde::Format,
        )
        .expect("a renamed type and a generic map key must export");

    assert!(
        output.contains("export type PropertyKeyModel = {"),
        "the renamed type must export under its new name:\n{output}"
    );
    assert!(
        output.contains("map: { [key in K & PropertyKey]: string }"),
        "the generic map key must still reference the built-in `PropertyKey`:\n{output}"
    );
}

#[test]
fn selection_supports_arbitrary_values_and_nested_fields() {
    #[derive(Clone)]
    #[allow(dead_code)]
    struct Pet {
        name: &'static str,
        age: u32,
    }

    #[derive(Clone)]
    #[allow(dead_code)]
    struct User {
        id: u32,
        name: &'static str,
        pets: Vec<Pet>,
    }

    let user = User {
        id: 1,
        name: "Monty",
        pets: vec![Pet {
            name: "Tux",
            age: 2,
        }],
    };
    let selection = specta_util::selection!(user, {
        __typename: "User",
        name,
        pets: [{ name }],
    });

    fn datatype_of<T: Type>(_: &T, types: &mut Types) -> DataType {
        T::definition(types)
    }

    let mut types = Types::default();
    let dt = datatype_of(&selection, &mut types);
    let rendered = primitives::inline(&Typescript::default(), &types, &dt).unwrap();
    assert_eq!(
        rendered,
        "{\n\t__typename: string,\n\tname: string,\n\tpets: {\n\t\tname: string,\n\t}[],\n}"
    );
}

specta_typescript::branded!(pub struct QualifiedBrand(String) as "qualifiedBrand");

#[derive(Type)]
struct UsesQualifiedBrand {
    value: QualifiedBrand,
}

#[test]
fn branded_macro_supports_qualified_invocation() {
    let output = Typescript::default()
        .export(
            &Types::default().register::<UsesQualifiedBrand>(),
            specta_serde::Format,
        )
        .expect("qualified branded! invocation should work");

    assert!(
        output.contains("value: string & {"),
        "the qualified branded! expansion should render its brand:\n{output}"
    );
}

/// The `branded!` expansion must not resolve standard library items through
/// names the invoking module shadows.
#[test]
fn branded_macro_is_hygienic_against_shadowed_std_items() {
    mod shadowed {
        #![allow(dead_code)]

        pub struct Cow;
        pub struct None;
        pub struct Option;
        pub struct Some;
        pub struct String;
        pub struct TypeId;

        specta_typescript::branded!(pub struct ShadowedId(u32) as "shadowedId");
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct UsesShadowedId {
        value: shadowed::ShadowedId,
    }

    let output = Typescript::default()
        .export(
            &Types::default().register::<UsesShadowedId>(),
            specta_serde::Format,
        )
        .unwrap();

    assert!(
        output.contains("value: number & { readonly __brand: \"shadowedId\" }"),
        "the expansion should ignore the shadowed names:\n{output}"
    );
}

#[test]
fn files_layout_refuses_to_delete_an_existing_regular_file() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("bindings");
    std::fs::write(&path, "hand-written file").unwrap();

    let error = Typescript::default()
        .layout(Layout::Files)
        .export_to(&path, &Types::default(), specta_serde::Format)
        .expect_err("a files layout must not replace a regular file");

    assert!(error.to_string().contains("Refusing to delete it"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hand-written file");
}

/// A format whose `map_type` maps the whole subtree it is given, like
/// `specta_serde::Format` does, and which is *not* idempotent: `u8` becomes
/// `str` and a second visit turns that into `bool`.
struct RecursiveNonIdempotent(Arc<AtomicUsize>);

impl Format for RecursiveNonIdempotent {
    fn map_types(&self, types: &Types) -> Result<Cow<'_, Types>, specta::FormatError> {
        Ok(Cow::Owned(types.clone()))
    }

    fn map_type(&self, _: &Types, dt: &DataType) -> Result<Cow<'_, DataType>, specta::FormatError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(Cow::Owned(map_subtree(dt.clone())))
    }
}

fn map_subtree(dt: DataType) -> DataType {
    match dt {
        DataType::Primitive(Primitive::u8) => DataType::Primitive(Primitive::str),
        DataType::Primitive(Primitive::str) => DataType::Primitive(Primitive::bool),
        DataType::Struct(mut strct) => {
            if let Fields::Named(named) = &mut strct.fields {
                for (_, field) in &mut named.fields {
                    if let Some(ty) = field.ty.take() {
                        field.ty = Some(map_subtree(ty));
                    }
                }
            }
            DataType::Struct(strct)
        }
        dt => dt,
    }
}

#[derive(Type)]
#[specta(collect = false)]
struct FormatsEachDatatypeOnce {
    value: u8,
}

#[test]
fn map_type_is_not_reapplied_inside_its_own_result() {
    let calls = Arc::new(AtomicUsize::new(0));
    let output = Typescript::default()
        .export(
            &Types::default().register::<FormatsEachDatatypeOnce>(),
            RecursiveNonIdempotent(calls.clone()),
        )
        .unwrap();

    assert!(output.contains("value: string"), "{output}");
    assert!(
        !output.contains("value: boolean"),
        "the already-mapped subtree was formatted a second time:\n{output}"
    );
    // The root reference and the named definition body. Roots are formatted
    // too, so an anonymous root is never rendered unformatted.
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "the root and each named definition should be formatted exactly once:\n{output}"
    );
}

/// Rewrites every `u64` to `string` and clones every other node, the way a
/// leaf-only formatter does.
struct U64AsString;

impl Format for U64AsString {
    fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, specta::FormatError> {
        Ok(Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, specta::FormatError> {
        Ok(Cow::Owned(match dt {
            DataType::Primitive(Primitive::u64) => Primitive::str.into(),
            dt => dt.clone(),
        }))
    }
}

specta_typescript::branded!(struct BrandedCount(u64) as "count");

/// A `Branded` payload is opaque to the shared traversal, so the TypeScript
/// exporter formats it itself; a `u64` inside one used to reach the renderer
/// unformatted and fail as a forbidden bigint.
/// https://github.com/specta-rs/specta/pull/645#discussion_r4711252551
#[test]
fn branded_payloads_are_formatted() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct HasBrandedCount {
        count: BrandedCount,
    }

    let output = Typescript::default()
        .export(&Types::default().register::<HasBrandedCount>(), U64AsString)
        .expect("the formatter rewrites the branded u64");
    assert!(
        output.contains("string & { readonly __brand: \"count\" }"),
        "{output}"
    );
}

/// The fragment walk follows the shared rule: an owned result equal to its
/// input is unchanged, so its children are still formatted.
/// https://github.com/specta-rs/specta/pull/645#discussion_r4711252551
#[test]
fn fragments_descend_into_owned_unchanged_nodes() {
    let mut types = Types::default();
    let dt = <(u64, Vec<u64>)>::definition(&mut types);
    let output = Exporter::from(Typescript::default())
        .framework_runtime(move |exporter| exporter.inline(&dt).map(Cow::Owned))
        .export(&types, U64AsString)
        .expect("the fragment's u64 leaves are formatted");
    assert!(output.contains("[string, string[]]"), "{output}");
}

/// A formatter may replace a `Branded` built by hand with one whose payload it
/// already formatted. That is a changed owned result, so `Types::format` does
/// not descend into it and the payload is not formatted a second time.
/// https://github.com/specta-rs/specta/pull/645
#[test]
fn formatter_made_branded_payloads_are_not_formatted_again() {
    use specta_typescript::Branded;

    /// Replaces a branded `i8` with a branded `i16`, and rewrites `i16` to
    /// `String`, so formatting the new payload again would change it.
    struct Rebrand;

    impl Format for Rebrand {
        fn map_types<'a>(
            &'a self,
            types: &'a Types,
        ) -> Result<Cow<'a, Types>, specta::FormatError> {
            Ok(Cow::Borrowed(types))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, specta::FormatError> {
            Ok(match dt {
                DataType::Primitive(Primitive::i16) => Cow::Owned(Primitive::str.into()),
                DataType::Reference(Reference::Opaque(reference)) => {
                    match reference.downcast_ref::<Branded>() {
                        Some(branded) if *branded.ty() == DataType::Primitive(Primitive::i8) => {
                            Cow::Owned(
                                Reference::opaque(Branded::new(
                                    branded.brand().clone(),
                                    Primitive::i16.into(),
                                ))
                                .into(),
                            )
                        }
                        _ => Cow::Borrowed(dt),
                    }
                }
                dt => Cow::Borrowed(dt),
            })
        }
    }

    let mut types = Types::default();
    let mut ndt = NamedDataType::new("HasRebranded");
    ndt.ty = Some(
        specta::datatype::Struct::named()
            .field(
                "value",
                specta::datatype::Field::new(
                    Reference::opaque(Branded::new("small", Primitive::i8.into())).into(),
                ),
            )
            .build(),
    );
    types.declare(ndt);

    let output = Typescript::default()
        .export(&types, Rebrand)
        .expect("the rebranded payload renders");
    assert!(
        output.contains("value: number & { readonly __brand: \"small\" }"),
        "{output}"
    );
}

specta_typescript::branded!(struct BrandedSmall(i8) as "small");

/// A formatter may replace a `branded!` type's inline reference with one whose
/// payload it already formatted. That is a changed owned result, so the payload
/// is not formatted a second time.
/// https://github.com/specta-rs/specta/pull/645
#[test]
fn formatter_rewritten_branded_payloads_are_not_formatted_again() {
    use specta::datatype::NamedReferenceType;

    /// Replaces a branded `i8` payload with `i16`, and rewrites `i16` to
    /// `String`, so formatting the new payload again would change it.
    struct Rebrand;

    impl Format for Rebrand {
        fn map_types<'a>(
            &'a self,
            types: &'a Types,
        ) -> Result<Cow<'a, Types>, specta::FormatError> {
            Ok(Cow::Borrowed(types))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, specta::FormatError> {
            Ok(match dt {
                DataType::Primitive(Primitive::i16) => Cow::Owned(Primitive::str.into()),
                DataType::Reference(Reference::Named(reference))
                    if matches!(
                        &reference.inner,
                        NamedReferenceType::Inline { dt, .. }
                            if **dt == DataType::Primitive(Primitive::i8)
                    ) =>
                {
                    let mut reference = reference.clone();
                    if let NamedReferenceType::Inline { dt, .. } = &mut reference.inner {
                        **dt = Primitive::i16.into();
                    }
                    Cow::Owned(Reference::Named(reference).into())
                }
                dt => Cow::Borrowed(dt),
            })
        }
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct HasSmall {
        value: BrandedSmall,
    }

    let output = Typescript::default()
        .export(&Types::default().register::<HasSmall>(), Rebrand)
        .expect("the rebranded payload renders");
    assert!(
        output.contains("value: number & { readonly __brand: \"small\" }"),
        "{output}"
    );
}

#[derive(Type, serde::Serialize, serde::Deserialize)]
#[specta(collect = false)]
struct Directional {
    #[serde(rename(serialize = "outName", deserialize = "inName"))]
    name: String,
}

specta_typescript::branded!(#[derive(serde::Serialize, serde::Deserialize)] struct BrandedDirectional(Directional) as "dir");

#[derive(Type, serde::Serialize, serde::Deserialize)]
#[specta(collect = false)]
struct SplitHolder {
    branded: BrandedDirectional,
    plain: Directional,
}

/// The rendered declaration `name` in `output`.
fn declaration<'a>(output: &'a str, name: &str) -> &'a str {
    let start = output
        .find(&format!("export type {name} = "))
        .unwrap_or_else(|| panic!("{name} is exported: {output}"));
    let rest = &output[start..];
    &rest[..rest.find("\n};").map_or(rest.len(), |end| end + 3)]
}

/// Each half of a split holder references the matching half of a split type
/// behind a branded type, as it does for a plain field. Both halves used to
/// reference `Directional_Serialize`, so a client following the deserialize
/// type sent `outName` and Serde rejected it.
/// https://github.com/specta-rs/specta/pull/645#issuecomment-7475448795
#[test]
fn branded_payloads_follow_the_phase_split() {
    let output = Typescript::default()
        .export(
            &Types::default().register::<SplitHolder>(),
            specta_serde::PhasesFormat,
        )
        .unwrap();

    assert_eq!(
        declaration(&output, "SplitHolder_Serialize"),
        "export type SplitHolder_Serialize = {\n\tbranded: Directional_Serialize & { readonly __brand: \"dir\" },\n\tplain: Directional_Serialize,\n};"
    );
    assert_eq!(
        declaration(&output, "SplitHolder_Deserialize"),
        "export type SplitHolder_Deserialize = {\n\tbranded: Directional_Deserialize & { readonly __brand: \"dir\" },\n\tplain: Directional_Deserialize,\n};"
    );
}

/// A holder that reaches a split type only through a branded type still splits.
/// https://github.com/specta-rs/specta/pull/645#issuecomment-7475448795
#[test]
fn a_split_type_behind_a_branded_splits_its_holder() {
    #[derive(Type, serde::Serialize, serde::Deserialize)]
    #[specta(collect = false)]
    struct BrandedOnly {
        branded: BrandedDirectional,
    }

    let output = Typescript::default()
        .export(
            &Types::default().register::<BrandedOnly>(),
            specta_serde::PhasesFormat,
        )
        .unwrap();

    assert!(
        declaration(&output, "BrandedOnly_Serialize")
            .contains("branded: Directional_Serialize & { readonly __brand: \"dir\" }"),
        "{output}"
    );
    assert!(
        declaration(&output, "BrandedOnly_Deserialize")
            .contains("branded: Directional_Deserialize & { readonly __brand: \"dir\" }"),
        "{output}"
    );
}

/// The `branded_type_impl` callback receives a `Branded` with the brand and
/// the formatted payload of a `branded!` type.
#[test]
fn branded_type_callback_receives_brand_and_payload() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct HasBrandedCount {
        count: BrandedCount,
    }

    let output = Typescript::default()
        .branded_type_impl(|exporter, branded| {
            Ok(Cow::Owned(format!(
                "Brand<{}, {}>",
                branded.brand(),
                exporter.inline(branded.ty())?
            )))
        })
        .export(&Types::default().register::<HasBrandedCount>(), U64AsString)
        .unwrap();
    assert!(output.contains("count: Brand<count, string>"), "{output}");
}

specta_typescript::branded!(struct BrandedId<T>(T) as "id");

/// Each use of a generic branded type expands its own payload.
#[test]
fn generic_branded_types_render_per_instantiation() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct Ids {
        number: BrandedId<u32>,
        text: BrandedId<String>,
    }

    let output = Typescript::default()
        .export(&Types::default().register::<Ids>(), specta_serde::Format)
        .unwrap();
    assert!(
        output.contains("number: number & { readonly __brand: \"id\" }"),
        "{output}"
    );
    assert!(
        output.contains("text: string & { readonly __brand: \"id\" }"),
        "{output}"
    );
    assert!(!output.contains("export type BrandedId"), "{output}");
}

/// Other exporters ignore the brand and render a branded type as its payload.
/// They used to reject it as an unsupported opaque reference.
/// https://github.com/specta-rs/specta/pull/645#issuecomment-7475448795
#[test]
fn branded_types_render_as_their_payload_in_other_exporters() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct HasBrandedSmall {
        value: BrandedSmall,
    }

    let types = Types::default().register::<HasBrandedSmall>();
    let go = specta_go::Go::default()
        .export(&types, specta_serde::Format)
        .expect("Go renders the payload");
    assert!(go.contains("Value int8"), "{go}");

    let zod = specta_zod::Zod::default()
        .export(&types, specta_serde::Format)
        .expect("Zod renders the payload");
    assert!(zod.contains("value: z.int().min(-128).max(127)"), "{zod}");

    let swift = specta_swift::Swift::default()
        .export(&types, specta_serde::Format)
        .expect("Swift renders the payload");
    assert!(swift.contains("value: Int8"), "{swift}");

    let kotlin = specta_kotlin::Kotlin::default()
        .export(&types, specta_serde::Format)
        .expect("Kotlin renders the payload");
    assert!(kotlin.contains("value: kotlin.Byte"), "{kotlin}");
}

/// JSDoc renders a `branded!` type like TypeScript does.
#[test]
fn jsdoc_renders_branded_types() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct Ids {
        number: BrandedId<u32>,
    }

    let output = specta_typescript::JSDoc::default()
        .export(&Types::default().register::<Ids>(), specta_serde::Format)
        .unwrap();
    assert!(
        output.contains("@property {number & { readonly __brand: \"id\" }} number"),
        "{output}"
    );
}
