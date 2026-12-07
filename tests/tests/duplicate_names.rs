//! Every exporter must report two declarations which export under the same
//! name. They used to merge silently when the identity was the Rust path; each
//! `impl Type` now has its own identity.

use specta::{Type, Types, datatype::NamedDataType};

/// Two expansions of the same `macro_rules!` branch. They share a name, module
/// and (for the repetition case) source location, so they used to merge.
fn duplicate_types(same_shape: bool) -> Types {
    fn twins(types: &mut Types, same_shape: bool) {
        macro_rules! collect {
            ($($field:ty),* $(,)?) => {{
                $({
                    #[derive(Type)]
                    #[specta(collect = false)]
                    struct Local {
                        value: $field,
                    }

                    let _ = <Local as Type>::definition(types);
                })*
            }};
        }

        if same_shape {
            collect!(u32, u32)
        } else {
            collect!(bool, u32)
        }
    }

    let mut types = Types::default();
    twins(&mut types, same_shape);
    types
}

fn assert_duplicate_error<T, E: std::fmt::Display>(result: Result<T, E>) {
    let error = result.err().expect("expected a duplicate-name error");
    let message = error.to_string();
    assert!(
        message.to_lowercase().contains("duplicate"),
        "expected a duplicate-name error, got: {message}"
    );
}

/// Two hidden entries with the same name, such as the `inline` implementations
/// of two majors of one crate. They declare nothing, so no exporter may treat
/// them as a clash.
fn hidden_duplicate_types() -> Types {
    let mut types = Types::default();
    for _ in 0..2 {
        NamedDataType::new("Hidden", &mut types, |_, _, _| {});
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
    for same_shape in [false, true] {
        let types = duplicate_types(same_shape);

        assert_duplicate_error(
            specta_typescript::Typescript::default().export(&types, specta_serde::Format),
        );
        assert_duplicate_error(specta_swift::Swift::default().export(&types, specta_serde::Format));
        assert_duplicate_error(specta_go::Go::default().export(&types, specta_serde::Format));
        assert_duplicate_error(
            specta_kotlin::Kotlin::default().export(&types, specta_serde::Format),
        );
        assert_duplicate_error(specta_java::Java::default().export(&types, specta_serde::Format));
        assert_duplicate_error(specta_csharp::CSharp::new().export(&types, specta_serde::Format));
        assert_duplicate_error(
            specta_python::Python::default().export(&types, specta_serde::Format),
        );
        assert_duplicate_error(specta_rust::Rust::default().export(&types, specta_serde::Format));
        assert_duplicate_error(specta_zod::Zod::default().export(&types, specta_serde::Format));
        assert_duplicate_error(
            specta_valibot::Valibot::default().export(&types, specta_serde::Format),
        );
        assert_duplicate_error(
            specta_effect::Effect::default().export(&types, specta_serde::Format),
        );
        assert_duplicate_error(
            specta_jsonschema::JsonSchema::default().export(&types, specta_serde::Format),
        );
        assert_duplicate_error(
            specta_openapi::OpenApi::default().export(&types, specta_serde::Format),
        );
        assert_duplicate_error(specta_rescript::ReScript::default().export(&types));

        let project = elm_project();
        assert_duplicate_error(
            specta_elm::Elm::init(types, project.path())
                .expect("elm project")
                .export(specta_elm::exporter::SingleFile("Types")),
        );
    }
}

#[test]
fn every_exporter_ignores_duplicate_hidden_entries() {
    assert!(
        specta_typescript::Typescript::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_swift::Swift::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_go::Go::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_kotlin::Kotlin::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_java::Java::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_csharp::CSharp::new()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_python::Python::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_rust::Rust::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_zod::Zod::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_valibot::Valibot::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_effect::Effect::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_jsonschema::JsonSchema::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_openapi::OpenApi::default()
            .export(&hidden_duplicate_types(), specta_serde::Format)
            .is_ok()
    );
    assert!(
        specta_rescript::ReScript::default()
            .export(&hidden_duplicate_types())
            .is_ok()
    );

    let project = elm_project();
    assert!(
        specta_elm::Elm::init(hidden_duplicate_types(), project.path())
            .expect("elm project")
            .export(specta_elm::exporter::SingleFile("Types"))
            .is_ok()
    );
}
