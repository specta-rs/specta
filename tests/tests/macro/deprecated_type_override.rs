//! The derive only allows `deprecated` for an item that is deprecated or
//! allows it, so a deprecated type named in an attribute still warns.
#![deny(deprecated)]

use specta::Type;

#[derive(Type)]
#[specta(collect = false)]
#[deprecated]
pub struct OldType;

#[derive(Type)]
#[specta(collect = false)]
pub struct Overridden {
    #[specta(type = OldType)]
    pub value: String,
}

fn main() {}
