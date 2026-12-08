//! The collection example from the README. Kept as a compile check.

#![allow(missing_docs)]

use serde::Serialize;
use specta::Type;
use specta_typescript::Typescript;

#[derive(Type, Serialize)]
pub enum MyEither<L, R> {
    Left(L),
    Right(R),
}

#[derive(Type, Serialize)]
pub struct GenericType<A> {
    pub my_field: String,
    pub generic: A,
}

#[derive(Type, Serialize)]
pub enum MyEnum {
    A,
    B,
    C,
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
pub struct DontExportMe {
    #[allow(dead_code)]
    field: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let types = specta::collect();
    let output = Typescript::default().export(&types, specta_serde::Format)?;

    check(&output);

    Ok(())
}

/// The README promises this output.
fn check(output: &str) {
    assert!(output.contains("MyEnum"), "{output}");
    assert!(!output.contains("DontExportMe"), "{output}");
}
