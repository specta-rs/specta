//! The Effect Schema example from the README. Kept as a compile check.

#![allow(missing_docs)]

use serde::Serialize;
use specta::{Type, Types};
use specta_effect::Effect;

#[derive(Type, Serialize)]
pub struct User {
    pub id: u32,
    pub name: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let types = Types::default().register::<User>();
    Effect::default().export_to("./schemas.ts", &types, specta_serde::Format)?;

    Ok(())
}
