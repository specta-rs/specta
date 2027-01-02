//! The main example from the README. Kept as a compile check.

#![allow(missing_docs)]

use serde::Serialize;
use specta::{Type, Types};
use specta_swift::Swift;
use specta_typescript::Typescript;

#[derive(Type, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: u32,
    pub display_name: String,
    pub email: Option<String>,
    pub role: Role,
}

#[derive(Type, Serialize)]
pub enum Role {
    Admin,
    Member,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Registering `User` also registers every type it references, like `Role`.
    let types = Types::default().register::<User>();

    let typescript = Typescript::default().export(&types, specta_serde::Format)?;
    let swift = Swift::default().export(&types, specta_serde::Format)?;

    check(&typescript, &swift);

    Ok(())
}

/// The README promises this output.
fn check(typescript: &str, swift: &str) {
    assert!(typescript.contains("displayName: string"), "{typescript}");
    assert!(typescript.contains("email?: string | null"), "{typescript}");
    assert!(swift.contains("public struct User"), "{swift}");
}
