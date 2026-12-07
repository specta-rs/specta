//! Error order in validation.
//!
//! Validation follows named references. `main` followed them depth-first, so a
//! reference's error was reported before the rest of the referring datatype was
//! checked; the queued walk reported the referring datatype's own error first,
//! and visited sibling references in reverse order.

use serde::{Deserialize, Serialize};
use specta::{Type, Types};
use specta_typescript::Typescript;

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FirstInvalid {
    #[serde(flatten)]
    first: Vec<u8>,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct SecondInvalid {
    #[serde(flatten)]
    second: Vec<u8>,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct RefersToBoth {
    first: FirstInvalid,
    second: SecondInvalid,
}

/// `main` reports the first field's error; a LIFO queue reports the last one.
#[test]
fn validation_reports_the_first_reference_error() {
    let types = Types::default().register::<RefersToBoth>();

    for (name, format) in [
        ("Format", &specta_serde::Format as &dyn specta::Format),
        ("PhasesFormat", &specta_serde::PhasesFormat),
    ] {
        let err = Typescript::default()
            .export(&types, format)
            .expect_err("both followers flatten a sequence");

        assert!(
            err.to_string().contains("FirstInvalid.first"),
            "{name}: expected the first field's error, got: {err}"
        );
    }
}
