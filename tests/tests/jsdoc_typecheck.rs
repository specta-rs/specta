//! Regression tests for JSDoc type descriptions that TypeScript must be able
//! to resolve with `--checkJs`.
//!
//! The generated bindings are plain JavaScript, so a broken type description
//! only fails when a consumer typechecks the file. These tests assert the
//! emitted tags and, when a TypeScript compiler is available, feed the output
//! to `tsc` directly.

use std::{path::Path, process::Command};

use specta::{Type, Types};
use specta_typescript::JSDoc;
use tempfile::TempDir;

/// Locate a TypeScript compiler, if one is installed.
///
/// Mirrors the lookup in `typescript_precedence.rs`: `SPECTA_TSC` overrides
/// it, and setting it to an empty value is an error rather than a silent skip.
fn typescript_compiler() -> Option<Vec<String>> {
    if let Ok(command) = std::env::var("SPECTA_TSC") {
        let parts = command
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(
            !parts.is_empty(),
            "SPECTA_TSC is set but does not resolve to a command"
        );
        return Some(parts);
    }

    [
        vec!["tsc".to_string()],
        vec!["bunx".to_string(), "tsc".to_string()],
        vec![
            "npx".to_string(),
            "--yes".to_string(),
            "--package".to_string(),
            "typescript".to_string(),
            "tsc".to_string(),
        ],
    ]
    .into_iter()
    .find(|candidate| {
        Command::new(&candidate[0])
            .args(&candidate[1..])
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    })
}

/// Typecheck a generated JSDoc file plus the assertions appended to it.
fn typecheck(name: &str, source: &str) {
    let Some(mut compiler) = typescript_compiler() else {
        eprintln!("skipping JSDoc typecheck: no `tsc` on PATH (set SPECTA_TSC to override)");
        return;
    };

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(".temp");
    std::fs::create_dir_all(&root).unwrap();
    let temp = TempDir::new_in(root).unwrap();
    let file = temp.path().join(format!("{name}.js"));
    std::fs::write(&file, source).unwrap();

    let program = compiler.remove(0);
    let output = Command::new(&program)
        .args(&compiler)
        .args([
            "--allowJs",
            "--checkJs",
            "--noEmit",
            "--strict",
            "--skipLibCheck",
            "--target",
            "es2022",
            "--module",
            "esnext",
            "--moduleResolution",
            "bundler",
            file.to_str().unwrap(),
        ])
        .output()
        .unwrap_or_else(|error| panic!("failed to run {program:?}: {error}"));

    assert!(
        output.status.success(),
        "generated JSDoc failed to typecheck:\n{}\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        std::fs::read_to_string(&file).unwrap(),
    );
}

#[derive(Type)]
#[specta(collect = false)]
struct Generic<T> {
    value: T,
}

#[derive(Type)]
#[specta(collect = false)]
struct Chained<T = String, U = T> {
    first: T,
    second: U,
}

#[derive(Type)]
#[specta(collect = false)]
struct Concrete {
    generic: Generic<String>,
    chained: Chained<u32>,
}

/// A generic typedef must declare its parameters with `@template` and keep
/// the bare name in `@typedef`. The previous output used an illegal alias
/// name (`Generic<T>`), leaving `T` unbound and every instantiation
/// rejected with TS2315.
#[test]
fn generic_typedefs_typecheck() {
    let types = Types::default()
        .register::<Concrete>()
        .register::<Generic<String>>();
    let output = JSDoc::default()
        .export(&types, specta_serde::Format)
        .expect("JSDoc export should succeed");

    assert!(
        output.contains("@template T"),
        "a generic typedef must declare its parameter:\n{output}"
    );
    assert!(
        output.contains("@template [T=string]"),
        "a generic default must be preserved:\n{output}"
    );
    assert!(
        output.contains("@template [U=T]"),
        "a default referring to another parameter must be preserved:\n{output}"
    );
    assert!(
        !output.contains("Generic<T>"),
        "the typedef name must not carry its generic parameters:\n{output}"
    );

    typecheck(
        "generic-typedefs",
        &format!(
            r#"{output}
/** @type {{Generic<string>}} */
const generic = {{ value: "x" }};
/** @type {{Chained<number>}} */
const chained = {{ first: 1, second: 2 }};
/** @type {{Chained<number, string>}} */
const chainedExplicit = {{ first: 1, second: "y" }};
/** @type {{Concrete}} */
const concrete = {{
	generic: {{ value: "x" }},
	chained: {{ first: 1, second: 2 }},
}};
void generic;
void chained;
void chainedExplicit;
void concrete;
"#
        ),
    );
}

#[derive(Type)]
#[specta(collect = false)]
struct Defaulted {
    value: String,
}

#[derive(Type)]
#[specta(collect = false)]
struct Defaulting<T = Defaulted> {
    value: T,
}

/// A generic default that renders across multiple lines (an inline struct)
/// must keep the comment prefix on every line. Writing the default straight
/// into the block ended the comment after the first line of the struct.
#[test]
fn multiline_generic_default_typechecks() {
    let types = Types::default().register::<Defaulting<String>>();
    let output = JSDoc::default()
        .export(&types, specta_serde::Format)
        .expect("JSDoc export should succeed");

    let block = output
        .split("/**")
        .find(|block| block.contains("@template [T="))
        .expect("the struct default must be emitted as an @template default");

    for line in block.lines() {
        if line.trim_end().ends_with("*/") {
            break;
        }
        assert!(
            line.is_empty() || line.starts_with("\t*"),
            "every line of the JSDoc comment must carry its prefix:\n{output}"
        );
    }

    typecheck(
        "multiline-generic-default",
        &format!(
            r#"{output}
/** @type {{Defaulting<string>}} */
const defaulting = {{ value: "x" }};
/** @type {{Defaulting<{{ value: string }}>}} */
const defaulted = {{ value: {{ value: "x" }} }};
void defaulting;
void defaulted;
"#
        ),
    );
}

mod prefixed {
    use super::*;

    #[derive(Type)]
    #[specta(collect = false)]
    pub struct Nested {
        pub value: String,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    pub struct Envelope<T> {
        pub value: T,
    }

    #[derive(Type)]
    #[specta(collect = false)]
    pub struct Wrapper {
        pub nested: Nested,
        pub envelope: Envelope<String>,
    }
}

/// Mirrors `specta_typescript`'s `module_prefixed_type_name`, minus the `r#` stripping this module path never needs.
fn module_prefixed_name(module_path: &str, name: &str) -> String {
    let mut prefixed = module_path.split("::").collect::<Vec<_>>().join("_");
    prefixed.push('_');
    prefixed.push_str(name);
    prefixed
}

/// `Layout::ModulePrefixedName` references types by their module-prefixed
/// name, but declarations used the bare type name. The generated JSDoc then
/// referenced names that were never declared (TS2304).
#[test]
fn module_prefixed_names_typecheck() {
    let types = Types::default().register::<prefixed::Wrapper>();
    let output = JSDoc::default()
        .layout(specta_typescript::Layout::ModulePrefixedName)
        .export(&types, specta_serde::Format)
        .expect("JSDoc export should succeed");

    let module_path = format!("{}::prefixed", module_path!());
    let wrapper = module_prefixed_name(&module_path, "Wrapper");
    let nested = module_prefixed_name(&module_path, "Nested");
    let envelope = module_prefixed_name(&module_path, "Envelope");

    for name in [&wrapper, &nested, &envelope] {
        assert!(
            output.contains(&format!("}} {name}")),
            "the declaration for `{name}` must use its prefixed name:\n{output}"
        );
    }

    typecheck(
        "module-prefixed-names",
        &format!(
            r#"{output}
/** @type {{{wrapper}}} */
const wrapper = {{
	nested: {{ value: "x" }},
	envelope: {{ value: "x" }},
}};
void wrapper;
"#
        ),
    );
}
