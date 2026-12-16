//! Declaration identity: one declaration per `impl Type` by default, and an
//! opt-in shared identity through `#[specta(identity(key = ..., version = ...))]`.

use std::panic::{self, AssertUnwindSafe};

use specta::{
    Type, Types,
    datatype::{DataType, NamedReference, Reference},
};

fn named_reference(data_type: DataType) -> NamedReference {
    match data_type {
        DataType::Reference(Reference::Named(reference)) => reference,
        other => panic!("expected a named reference, got {other:?}"),
    }
}

fn exported_name(types: &Types, reference: &NamedReference) -> String {
    types
        .get(reference)
        .unwrap_or_else(|| panic!("reference has no declaration: {reference:?}"))
        .name
        .to_string()
}

#[derive(Type)]
#[specta(collect = false)]
struct Generic<T>(T);

#[test]
fn one_declaration_per_generic_type() {
    let mut types = Types::default();

    let a = named_reference(Generic::<u32>::definition(&mut types));
    let b = named_reference(Generic::<String>::definition(&mut types));

    // Different instantiations have different use-site references but resolve to
    // the one declaration for the generic type.
    // Hidden inline entries (such as `String`) count towards `len` but are not
    // declarations.
    assert_eq!(
        types.iter_unsorted().filter(|ndt| ndt.ty.is_some()).count(),
        1
    );
    assert_ne!(a, b);
    assert!(Reference::Named(a.clone()).ty_eq(&Reference::Named(b.clone())));
    assert_eq!(exported_name(&types, &a), "Generic");
    assert_eq!(exported_name(&types, &b), "Generic");
}

fn twin_types(types: &mut Types) -> Vec<DataType> {
    // Both expansions come from one `macro_rules!` invocation, so their source
    // positions are identical. They used to share a sentinel and silently
    // merge; each expansion now has its own marker identity.
    macro_rules! collect {
        ($($field:ty),* $(,)?) => {{
            let mut out = Vec::new();
            $({
                #[derive(Type)]
                #[specta(collect = false)]
                struct Local {
                    value: $field,
                }

                out.push(<Local as Type>::definition(types));
            })*
            out
        }};
    }

    collect!(bool, u32)
}

#[test]
fn macro_twins_are_distinct_declarations() {
    let mut types = Types::default();
    let twins = twin_types(&mut types);
    assert_eq!(twins.len(), 2);
    assert_eq!(types.named_len(), 2);

    let names = twins
        .into_iter()
        .map(named_reference)
        .map(|reference| exported_name(&types, &reference))
        .collect::<Vec<_>>();
    assert_eq!(names, ["Local", "Local"]);

    // The shapes differ, proving the second declaration was not replaced by the
    // first.
    let bodies = types
        .iter_sorted()
        .filter_map(|ndt| ndt.ty.as_ref())
        .collect::<Vec<_>>();
    assert_ne!(bodies[0], bodies[1]);
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::key", version = 1))]
struct KeyV1 {
    a: bool,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::key", version = 2))]
struct KeyV2 {
    b: u32,
}

fn register_keyed(order: bool) -> (Types, NamedReference, NamedReference) {
    let mut types = Types::default();
    let (first, second) = if order {
        (
            named_reference(KeyV1::definition(&mut types)),
            named_reference(KeyV2::definition(&mut types)),
        )
    } else {
        (
            named_reference(KeyV2::definition(&mut types)),
            named_reference(KeyV1::definition(&mut types)),
        )
    };
    let v1 = if order { first.clone() } else { second.clone() };
    let v2 = if order { second.clone() } else { first.clone() };
    (types, v1, v2)
}

#[test]
fn highest_keyed_version_wins_in_both_orders() {
    for order in [true, false] {
        let (types, v1, v2) = register_keyed(order);

        assert_eq!(types.named_len(), 1);
        assert_eq!(exported_name(&types, &v2), "KeyV2");
        // References from the older implementation converge on the winner.
        assert_eq!(exported_name(&types, &v1), "KeyV2");
        assert!(Reference::Named(v1.clone()).ty_eq(&Reference::Named(v2.clone())));

        let output = specta_typescript::Typescript::default()
            .export(&types, specta_serde::Format)
            .expect("export keyed type");
        assert!(output.contains("KeyV2"), "{output}");
        assert!(!output.contains("KeyV1"), "{output}");
    }
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::tie"))]
struct TieFirst {
    a: bool,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::tie"))]
struct TieSecond {
    b: u32,
}

#[test]
fn equal_keyed_versions_keep_the_first_registration() {
    for order in [true, false] {
        let mut types = Types::default();
        let (first, second) = if order {
            (
                named_reference(TieFirst::definition(&mut types)),
                named_reference(TieSecond::definition(&mut types)),
            )
        } else {
            (
                named_reference(TieSecond::definition(&mut types)),
                named_reference(TieFirst::definition(&mut types)),
            )
        };

        let expected = if order { "TieFirst" } else { "TieSecond" };
        assert_eq!(types.named_len(), 1);
        assert_eq!(exported_name(&types, &first), expected);
        assert_eq!(exported_name(&types, &second), expected);
    }
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::chain", version = 1))]
struct ChainV1 {
    next: ChainV2,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::chain", version = 2))]
struct ChainV2 {
    a: u32,
}

#[test]
fn a_newer_version_registered_mid_build_replaces_the_result() {
    let mut types = Types::default();
    let old = named_reference(ChainV1::definition(&mut types));

    assert_eq!(types.named_len(), 1);
    assert_eq!(exported_name(&types, &old), "ChainV2");
    assert!(matches!(
        types.get(&old).and_then(|ndt| ndt.ty.as_ref()),
        Some(DataType::Struct(_))
    ));
}

struct PanicWhenBuilt;

impl Type for PanicWhenBuilt {
    fn definition(_: &mut Types) -> DataType {
        panic!("the older version must not be built")
    }
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::skip", version = 1))]
struct SkipV1 {
    next: PanicWhenBuilt,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::skip", version = 2))]
struct SkipV2 {
    a: u32,
}

#[test]
fn an_older_version_after_the_winner_is_not_built() {
    let mut types = Types::default();
    let _ = SkipV2::definition(&mut types);
    let old = named_reference(SkipV1::definition(&mut types));

    assert_eq!(types.named_len(), 1);
    assert_eq!(exported_name(&types, &old), "SkipV2");
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::recursive"))]
struct Recursive {
    children: Vec<Recursive>,
}

#[test]
fn a_keyed_recursive_type_registers_once() {
    let mut types = Types::default();
    let reference = named_reference(Recursive::definition(&mut types));

    assert_eq!(
        types.iter_unsorted().filter(|ndt| ndt.ty.is_some()).count(),
        1
    );
    assert_eq!(exported_name(&types, &reference), "Recursive");
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::panic", version = 2))]
struct BuiltBeforePanic {
    a: u32,
}

struct RegisterThenPanic;

impl Type for RegisterThenPanic {
    fn definition(types: &mut Types) -> DataType {
        let _ = BuiltBeforePanic::definition(types);
        panic!("boom");
    }
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::panic", version = 1))]
struct Panicking {
    next: RegisterThenPanic,
}

#[test]
fn a_panicking_build_keeps_a_slot_owned_by_another_version() {
    let mut types = Types::default();
    let result = panic::catch_unwind(AssertUnwindSafe(|| Panicking::definition(&mut types)));
    assert!(result.is_err());

    assert_eq!(types.named_len(), 1);
    let declaration = types.iter_sorted().next().unwrap();
    assert_eq!(declaration.name, "BuiltBeforePanic");
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::extend", version = 1))]
struct ExtendV1 {
    a: bool,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::extend", version = 2))]
struct ExtendV2 {
    b: u32,
}

#[test]
fn extend_keeps_the_highest_version_in_both_directions() {
    let mut v1 = Types::default();
    let _ = ExtendV1::definition(&mut v1);

    let mut v2 = Types::default();
    let _ = ExtendV2::definition(&mut v2);

    let mut low_then_high = v1.clone();
    low_then_high.extend(&v2);
    assert_eq!(low_then_high.named_len(), 1);
    assert_eq!(low_then_high.iter_sorted().next().unwrap().name, "ExtendV2");

    let mut high_then_low = v2.clone();
    high_then_low.extend(&v1);
    assert_eq!(high_then_low.named_len(), 1);
    assert_eq!(high_then_low.iter_sorted().next().unwrap().name, "ExtendV2");
}

/// A named type that only the superseded version references stays in the
/// collection. It is a valid declaration and still exported.
#[derive(Type)]
#[specta(collect = false)]
struct Orphan {
    value: String,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::orphan", version = 1))]
struct OrphanV1 {
    orphan: Orphan,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::orphan", version = 2))]
struct OrphanV2 {
    value: u32,
}

#[test]
fn an_orphan_from_a_superseded_version_is_still_exported() {
    let mut types = Types::default();
    let _ = OrphanV1::definition(&mut types);
    let _ = OrphanV2::definition(&mut types);

    let names = types
        .iter_unsorted()
        .map(|ndt| ndt.name.to_string())
        .collect::<Vec<_>>();
    assert!(names.contains(&"Orphan".to_string()));
    assert!(names.contains(&"OrphanV2".to_string()));
    assert!(!names.contains(&"OrphanV1".to_string()));
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::down", version = 1))]
struct DownV1 {
    a: bool,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::down", version = 2))]
struct DownV2 {
    previous: DownV1,
}

#[test]
fn a_newer_version_reaching_an_older_one_gets_a_reference() {
    let mut types = Types::default();
    let newest = named_reference(DownV2::definition(&mut types));

    assert_eq!(types.named_len(), 1);
    assert_eq!(exported_name(&types, &newest), "DownV2");
    let body = types.get(&newest).and_then(|ndt| ndt.ty.as_ref()).unwrap();
    let DataType::Struct(structure) = body else {
        panic!("expected a struct");
    };
    let specta::datatype::Fields::Named(fields) = &structure.fields else {
        panic!("expected named fields");
    };
    assert!(fields.fields.iter().any(|(name, field)| {
        name == "previous"
            && matches!(
                field.ty.as_ref(),
                Some(DataType::Reference(Reference::Named(reference))) if reference == &newest
            )
    }));
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::mismatch", version = 1))]
struct MismatchV1<T> {
    value: T,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::mismatch", version = 2))]
struct MismatchV2<A, B> {
    a: A,
    b: B,
}

#[derive(Type)]
#[specta(collect = false)]
struct UsesMismatch {
    old: MismatchV1<u32>,
    new: MismatchV2<u32, String>,
}

#[test]
fn a_generic_mismatch_between_versions_is_documented_not_checked() {
    let mut types = Types::default();
    types.register_mut::<UsesMismatch>();

    let output = specta_typescript::Typescript::default()
        .export(&types, specta_serde::Format)
        .expect("TypeScript renders a missing generic as unknown");
    insta::assert_snapshot!("declaration-identity-generic-mismatch", output);

    // JSON Schema has no generic declarations, so an argument the winner does
    // not declare is dropped instead of panicking.
    assert!(
        specta_jsonschema::JsonSchema::default()
            .export(&types, specta_serde::Format)
            .is_ok()
    );
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::inline", version = 1), inline)]
struct InlineV1 {
    value: bool,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::inline", version = 2))]
struct InlineV2 {
    value: u32,
}

#[test]
fn an_inline_use_site_keeps_the_impl_it_called() {
    let mut types = Types::default();
    let inlined = InlineV1::definition(&mut types);
    let _ = InlineV2::definition(&mut types);

    let reference = named_reference(inlined);
    let specta::datatype::NamedReferenceType::Inline { .. } = &reference.inner else {
        panic!("expected an inline reference, got {:?}", reference.inner);
    };
    assert_eq!(exported_name(&types, &reference), "InlineV2");
}

#[test]
fn serde_phases_see_the_keyed_winner() {
    use specta::Format;

    let mut types = Types::default();
    let _ = KeyV1::definition(&mut types);
    let _ = KeyV2::definition(&mut types);

    let mapped = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("phases format");
    assert_eq!(
        mapped
            .iter_unsorted()
            .filter(|ndt| ndt.ty.is_some() && ndt.name == "KeyV2")
            .count(),
        1
    );
    assert_eq!(
        mapped
            .iter_unsorted()
            .filter(|ndt| ndt.name == "KeyV1")
            .count(),
        0
    );
}

fn phased_twin_types(types: &mut Types) {
    // Two expansions with the same name, module and source location, both of
    // which serde splits into phases. Their split declarations must not collapse
    // even though their identity metadata is identical.
    macro_rules! collect {
        ($($field:ty),* $(,)?) => {{
            $({
                #[derive(Type, serde::Serialize, serde::Deserialize)]
                #[specta(collect = false)]
                struct Local {
                    #[serde(skip_serializing_if = "Option::is_none")]
                    value: $field,
                }

                let _ = <Local as Type>::definition(types);
            })*
        }};
    }

    collect!(Option<u32>, Option<String>)
}

#[test]
fn serde_phases_do_not_collapse_macro_twins() {
    use specta::Format;

    let mut types = Types::default();
    phased_twin_types(&mut types);

    let mapped = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("phases format");
    assert_eq!(
        mapped
            .iter_unsorted()
            .filter(|ndt| ndt.ty.is_some() && ndt.name == "Local_Serialize")
            .count(),
        2
    );
}

fn keyed_types() -> Types {
    let mut types = Types::default();
    types.register_mut::<KeyV1>();
    types.register_mut::<KeyV2>();
    types
}

fn assert_winner_only(label: &str, output: &str) {
    let output_lower = output.to_lowercase();
    assert!(
        output_lower.contains("keyv2"),
        "{label} lost the winner:\n{output}"
    );
    assert!(
        !output_lower.contains("keyv1"),
        "{label} kept the superseded name:\n{output}"
    );
}

#[test]
fn every_exporter_renders_the_keyed_winner() {
    let types = keyed_types();

    let output = specta_typescript::Typescript::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("typescript", &output);

    let output = specta_swift::Swift::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("swift", &output);

    let output = specta_go::Go::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("go", &output);

    let output = specta_kotlin::Kotlin::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("kotlin", &output);

    let output = specta_java::Java::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("java", &output);

    let output = specta_csharp::CSharp::new()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("csharp", &output);

    let output = specta_python::Python::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("python", &output);

    let output = specta_rust::Rust::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("rust", &output);

    let output = specta_zod::Zod::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("zod", &output);

    let output = specta_valibot::Valibot::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("valibot", &output);

    let output = specta_effect::Effect::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("effect", &output);

    let output = specta_jsonschema::JsonSchema::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("jsonschema", &output);

    let output = specta_openapi::OpenApi::default()
        .export(&types, specta_serde::Format)
        .unwrap();
    assert_winner_only("openapi", &output);

    let output = specta_rescript::ReScript::default().export(&types).unwrap();
    assert_winner_only("rescript", &output);

    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join("src")).unwrap();
    std::fs::write(
        project.path().join("elm.json"),
        r#"{
  "type": "application",
  "source-directories": ["src"],
  "elm-version": "0.19.1",
  "dependencies": { "direct": {}, "indirect": {} },
  "test-dependencies": { "direct": {}, "indirect": {} }
}"#,
    )
    .unwrap();
    specta_elm::Elm::init(types, project.path())
        .unwrap()
        .export(specta_elm::exporter::SingleFile("Types"))
        .unwrap();
    let output = std::fs::read_to_string(project.path().join("src/Types.elm")).unwrap();
    assert_winner_only("elm", &output);
}

struct PanicWithoutRegistering;

impl Type for PanicWithoutRegistering {
    fn definition(_: &mut Types) -> DataType {
        panic!("boom");
    }
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::restore", version = 1))]
struct RestoreV1 {
    a: bool,
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::restore", version = 2))]
struct RestoreV2 {
    next: PanicWithoutRegistering,
}

#[test]
fn a_panicking_newer_version_restores_the_older_declaration() {
    let mut types = Types::default();
    let older = named_reference(RestoreV1::definition(&mut types));

    let result = panic::catch_unwind(AssertUnwindSafe(|| RestoreV2::definition(&mut types)));
    assert!(result.is_err());

    assert_eq!(types.named_len(), 1);
    assert_eq!(exported_name(&types, &older), "RestoreV1");
    assert!(
        specta_typescript::Typescript::default()
            .export(&types, specta_serde::Format)
            .is_ok()
    );
}

struct CaughtPanicPayload;

impl Type for CaughtPanicPayload {
    fn definition(_: &mut Types) -> DataType {
        panic!("boom");
    }
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::nested", version = 2))]
struct NestedV2 {
    next: CaughtPanicPayload,
}

struct CatchNestedV2;

impl Type for CatchNestedV2 {
    fn definition(types: &mut Types) -> DataType {
        let result = panic::catch_unwind(AssertUnwindSafe(|| NestedV2::definition(types)));
        assert!(result.is_err());
        <bool as Type>::definition(types)
    }
}

#[derive(Type)]
#[specta(collect = false, identity(key = "test::nested", version = 1))]
struct NestedV1 {
    next: CatchNestedV2,
}

#[test]
fn a_caught_nested_panic_keeps_the_outer_build() {
    let mut types = Types::default();
    let reference = named_reference(NestedV1::definition(&mut types));

    assert_eq!(types.named_len(), 1);
    assert_eq!(exported_name(&types, &reference), "NestedV1");
    assert!(
        specta_typescript::Typescript::default()
            .export(&types, specta_serde::Format)
            .is_ok()
    );
}

#[derive(Type, serde::Serialize, serde::Deserialize)]
#[serde(rename = "SameName")]
#[specta(collect = false)]
struct RenameA {
    a: bool,
}

#[derive(Type, serde::Serialize, serde::Deserialize)]
#[serde(rename = "SameName")]
#[specta(collect = false)]
struct RenameB {
    b: u32,
}

#[test]
fn renamed_types_keep_distinct_identities() {
    let mut types = Types::default();
    types.register_mut::<RenameA>();
    types.register_mut::<RenameB>();

    assert_eq!(types.named_len(), 2);
    assert!(
        specta_typescript::Typescript::default()
            .export(&types, specta_serde::Format)
            .is_err()
    );
}

/// A declaration's identity is stable across copies of the graph: the same
/// reference still names the same declaration in a clone.
#[test]
fn named_type_identity_survives_graph_copies() {
    use specta::datatype::{DataType, Reference};

    let mut types = Types::default();
    let DataType::Reference(Reference::Named(original)) =
        <IdentityItem as Type>::definition(&mut types)
    else {
        unreachable!("IdentityItem is a named type");
    };
    let DataType::Reference(Reference::Named(copied)) =
        <IdentityItem as Type>::definition(&mut types.clone())
    else {
        unreachable!("IdentityItem is a named type");
    };

    assert_eq!(original, copied);

    // A different declaration is a different identity.
    let other = {
        let mut ndt = specta::datatype::NamedDataType::new("Other");
        ndt.ty = Some(bool::definition(&mut Types::default()));
        types.clone().declare(ndt)
    };
    assert_ne!(original, other);
}

/// Editing a node only changes the value stored under its key. The identity
/// is the key and is not part of the value, so even replacing the whole
/// value cannot redirect a reference to another declaration.
#[test]
fn editing_a_named_type_keeps_its_identity() {
    use specta::datatype::{NamedDataType, Primitive};

    let mut types = Types::default();
    let a = {
        let mut ndt = NamedDataType::new("A");
        ndt.ty = Some(Primitive::bool.into());
        types.declare(ndt)
    };
    let b = {
        let mut ndt = NamedDataType::new("B");
        ndt.ty = Some(Primitive::u32.into());
        types.declare(ndt)
    };

    assert_ne!(a, b, "different declarations have different identities");

    // In-place edits touch only the targeted entry.
    types.get_mut(&a).expect("A is registered").docs = "edited".into();
    assert_eq!(types.get(&a).expect("A is registered").docs, "edited");
    assert_eq!(types.get(&b).expect("B is registered").docs, "");

    // Replacing the whole value replaces the contents only: there is no
    // identity in the value to disagree with the key, so nothing needs
    // repairing and both entries keep resolving.
    *types.get_mut(&a).expect("A is registered") = types.get(&b).unwrap().clone();

    let edited = types.get(&a).expect("A is still registered");
    assert_eq!(edited.name, "B", "the assignment replaced the contents");
    assert_eq!(
        types.get(&b).map(|ndt| ndt.name.as_ref()),
        Some("B"),
        "B is unchanged"
    );
    assert_eq!(types.named_len(), 2, "the entries did not merge");
    assert_ne!(a, b, "the declarations stay distinct");
}

#[derive(Type)]
#[specta(collect = false)]
struct IdentityItem {
    value: bool,
}

/// Renaming a derived declaration in place and then registering a type that
/// references it must keep resolving to the renamed declaration. A debug-only
/// identity check used to panic here.
/// https://github.com/specta-rs/specta/pull/645#discussion_r4711252469
#[test]
fn renaming_then_registering_a_dependent_keeps_the_rename() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct Shared {
        value: u32,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    struct Holder {
        shared: Shared,
    }

    let mut types = Types::default().register::<Shared>();
    types.for_each_named_mut(|ndt| {
        if ndt.name == "Shared" {
            ndt.name = "Renamed".into();
        }
    });
    let types = types.register::<Holder>();

    let mut names = types
        .iter_sorted()
        .map(|ndt| ndt.name.to_string())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["Holder", "Renamed"]);
}

/// Two `macro_rules!` twins share a name and source location, so ReScript
/// must not tell declarations apart by either when it restores the shapes the
/// serde format rewrote.
/// https://github.com/specta-rs/specta/pull/645
#[test]
fn rescript_keeps_macro_twins_distinct() {
    let mut types = Types::default();
    macro_rules! twins {
        ($($rename:literal $kind:ident { $($body:tt)* }),* $(,)?) => {
            $({
                #[derive(Type, serde::Serialize, serde::Deserialize)]
                #[specta(collect = false)]
                #[serde(rename = $rename)]
                $kind Local {
                    $($body)*
                }

                let _ = <Local as Type>::definition(&mut types);
            })*
        };
    }
    twins!("Units" enum { A, B }, "Record" struct { value: String });

    let locations = types
        .iter_unsorted()
        .filter(|ndt| ndt.name == "Local")
        .map(|ndt| ndt.location)
        .collect::<Vec<_>>();
    assert_eq!(locations.len(), 2);
    assert_eq!(
        locations[0], locations[1],
        "the twins share a source location"
    );

    let output = specta_rescript::ReScript::default()
        .with_serde()
        .export(&types)
        .unwrap();
    assert!(output.contains("type units = [#A | #B]"), "{output}");
    assert!(output.contains("type record = {"), "{output}");
    assert!(output.contains("value: string"), "{output}");
}

#[test]
fn identical_shape_macro_twins_remain_distinct_declarations() {
    let mut types = Types::default();
    macro_rules! identical_twins {
        ($($tag:ident),* $(,)?) => {{
            let mut refs = Vec::new();
            $({
                #[derive(Type)]
                #[specta(collect = false)]
                struct SameShape {
                    value: u32,
                }
                let _ = stringify!($tag);
                refs.push(named_reference(<SameShape as Type>::definition(&mut types)));
            })*
            refs
        }};
    }

    let refs = identical_twins!(first, second);
    assert_eq!(refs.len(), 2);
    assert_eq!(types.named_len(), 2);
    assert!(!Reference::Named(refs[0].clone()).ty_eq(&Reference::Named(refs[1].clone())));
}
