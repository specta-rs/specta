//! Deriving `Type` for a deprecated item, one with deprecated variants or
//! fields, or one that allows `deprecated`, must not warn: the user can only
//! silence their own code, not the derive's. This module fails to compile if
//! any derive below emits a `deprecated` warning.
#![deny(deprecated)]

use specta::{Type, Types};

#[derive(Type)]
#[deprecated = "use NewStruct"]
struct OldStruct {
    value: String,
}

#[derive(Type)]
#[specta(collect = false)]
#[deprecated]
struct OldTuple(String, u32);

#[derive(Type)]
#[specta(collect = false)]
#[deprecated]
struct OldUnit;

#[derive(Type)]
#[specta(collect = false)]
#[deprecated]
struct OldGeneric<T> {
    value: T,
}

#[derive(Type)]
#[specta(collect = false, inline)]
#[deprecated]
struct OldInline {
    value: String,
}

#[derive(Type)]
#[specta(collect = false, transparent)]
#[deprecated]
struct OldTransparent(String);

#[derive(Type)]
#[specta(collect = false)]
#[deprecated]
enum OldEnum<T> {
    Unit,
    Newtype(T),
    Named { value: String },
}

#[derive(Type)]
#[specta(collect = false)]
enum Members {
    #[deprecated]
    Unit,
    #[deprecated]
    Newtype(String),
    Named {
        #[deprecated]
        value: String,
    },
}

#[derive(Type)]
#[specta(collect = false)]
struct Fields {
    #[deprecated]
    value: String,
}

#[derive(Type)]
#[specta(collect = false)]
#[allow(deprecated)]
struct UsesDeprecated {
    old: OldStruct,
}

#[derive(Type)]
#[specta(collect = false)]
#[allow(deprecated, reason = "migrating off OldStruct")]
struct AllowsWithReason {
    old: OldStruct,
}

#[derive(Type)]
#[specta(collect = false)]
#[expect(deprecated)]
struct ExpectsDeprecated {
    old: OldStruct,
}

#[derive(Type)]
#[specta(collect = false)]
struct FieldAllows {
    #[allow(deprecated)]
    old: OldStruct,
}

#[derive(Type)]
#[specta(collect = false)]
enum VariantFieldAllows {
    Newtype(#[allow(deprecated)] OldStruct),
    Named {
        #[expect(deprecated)]
        old: OldStruct,
    },
}

#[test]
#[allow(deprecated)]
fn deprecated_items_derive_without_warnings() {
    Types::default()
        .register::<OldStruct>()
        .register::<OldTuple>()
        .register::<OldUnit>()
        .register::<OldGeneric<String>>()
        .register::<OldInline>()
        .register::<OldTransparent>()
        .register::<OldEnum<String>>()
        .register::<Members>()
        .register::<Fields>()
        .register::<UsesDeprecated>()
        .register::<AllowsWithReason>()
        .register::<ExpectsDeprecated>()
        .register::<FieldAllows>()
        .register::<VariantFieldAllows>();
}
