//! The multi-language example from the README. Kept as a compile check.

#![allow(missing_docs)]

use serde::Serialize;
use specta::{Type, Types};
use specta_swift::Swift;
use specta_typescript::Typescript;

#[derive(Type, Serialize)]
pub struct User {
    pub id: u32,
    pub name: String,
    pub email: Option<String>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let types = Types::default().register::<User>();

    let typescript = Typescript::default().export(&types, specta_serde::Format)?;
    let swift = Swift::default().export(&types, specta_serde::Format)?;

    check(&typescript, &swift);

    Ok(())
}

/// The README promises this output.
fn check(typescript: &str, swift: &str) {
    assert!(typescript.contains("email?: string | null"), "{typescript}");
    assert!(swift.contains("public struct User"), "{swift}");
}
