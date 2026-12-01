//! Every exporter must report two declarations which export under the same
//! name. They used to merge silently when the identity was the Rust path; each
//! `impl Type` now has its own identity.

use specta::{
    Types,
    datatype::{NamedDataType, Struct},
};

fn duplicate_types() -> Types {
    let mut types = Types::default();
    for _ in 0..2 {
        NamedDataType::new("Duplicate", &mut types, |_, ndt| {
            ndt.ty = Some(Struct::named().build());
        });
    }
    types
}

/// Two hidden entries with the same name, such as the `inline` implementations
/// of two majors of one crate. They declare nothing, so no exporter may treat
/// them as a clash.
fn hidden_duplicate_types() -> Types {
    let mut types = Types::default();
    for _ in 0..2 {
        NamedDataType::new("Hidden", &mut types, |_, _| {});
    }
    types
}

fn elm_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary directory");
    std::fs::create_dir_all(dir.path().join("src")).expect("source directory");
    std::fs::write(
        dir.path().join("elm.json"),
        r#"{
  "type": "application",
  "source-directories": ["src"],
  "elm-version": "0.19.1",
  "dependencies": { "direct": {}, "indirect": {} },
  "test-dependencies": { "direct": {}, "indirect": {} }
}"#,
    )
    .expect("elm.json");
    dir
}

#[test]
fn every_exporter_rejects_duplicate_declaration_names() {
    assert!(
        specta_typescript::Typescript::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_swift::Swift::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_go::Go::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_kotlin::Kotlin::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_java::Java::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_csharp::CSharp::new()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_python::Python::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_rust::Rust::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_zod::Zod::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_valibot::Valibot::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_effect::Effect::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_jsonschema::JsonSchema::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_openapi::OpenApi::default()
            .export(&duplicate_types(), specta_serde::Format)
            .is_err()
    );
    assert!(
        specta_rescript::ReScript::default()
            .export(&duplicate_types())
            .is_err()
    );

    let project = elm_project();
    let result = specta_elm::Elm::init(duplicate_types(), project.path())
        .expect("elm project")
        .export(specta_elm::exporter::SingleFile("Types"));
    assert!(result.is_err());
}

#[test]
fn every_exporter_ignores_duplicate_hidden_entries() {
    assert!(specta_typescript::Typescript::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_swift::Swift::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_go::Go::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_kotlin::Kotlin::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_java::Java::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_csharp::CSharp::new()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_python::Python::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_rust::Rust::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_zod::Zod::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_valibot::Valibot::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_effect::Effect::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_jsonschema::JsonSchema::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_openapi::OpenApi::default()
        .export(&hidden_duplicate_types(), specta_serde::Format)
        .is_ok());
    assert!(specta_rescript::ReScript::default()
        .export(&hidden_duplicate_types())
        .is_ok());

    let project = elm_project();
    assert!(
        specta_elm::Elm::init(hidden_duplicate_types(), project.path())
            .expect("elm project")
            .export(specta_elm::exporter::SingleFile("Types"))
            .is_ok()
    );
}
