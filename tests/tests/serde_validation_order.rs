//! Error order in validation.
//!
//! Validation follows named references. `main` followed them depth-first, so a
//! reference's error was reported before the rest of the referring datatype was
//! checked; the queued walk reported the referring datatype's own error first,
//! and visited sibling references in reverse order. It also walked declarations
//! as roots in hash order, so with several invalid declarations the first error
//! depended on the build.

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

/// Named to sort before the declarations it refers to, so this root is walked
/// first and the error it reaches through `first` is the depth-first one.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct ARefersToBoth {
    first: FirstInvalid,
    second: SecondInvalid,
}

/// `main` reports the first field's error; a LIFO queue reports the last one.
#[test]
fn validation_reports_the_first_reference_error() {
    let types = Types::default().register::<ARefersToBoth>();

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

macro_rules! invalid_pair {
    ($first:ident, $second:ident, $refers:ident) => {
        #[derive(Type, Serialize, Deserialize)]
        #[specta(collect = false)]
        struct $first {
            #[serde(flatten)]
            first: Vec<u8>,
        }

        #[derive(Type, Serialize, Deserialize)]
        #[specta(collect = false)]
        struct $second {
            #[serde(flatten)]
            second: Vec<u8>,
        }

        #[derive(Type, Serialize, Deserialize)]
        #[specta(collect = false)]
        struct $refers {
            first: $first,
            second: $second,
        }
    };
}

// Several renamed copies: declaration order used to come from hashing an
// `impl` marker, so which pair reported first depended on the build.
invalid_pair!(FirstA, SecondA, RefersA);
invalid_pair!(FirstB, SecondB, RefersB);
invalid_pair!(FirstC, SecondC, RefersC);
invalid_pair!(FirstD, SecondD, RefersD);
invalid_pair!(FirstE, SecondE, RefersE);
invalid_pair!(FirstF, SecondF, RefersF);
invalid_pair!(FirstG, SecondG, RefersG);
invalid_pair!(FirstH, SecondH, RefersH);
invalid_pair!(FirstI, SecondI, RefersI);
invalid_pair!(FirstJ, SecondJ, RefersJ);
invalid_pair!(FirstK, SecondK, RefersK);
invalid_pair!(FirstL, SecondL, RefersL);

/// Invalid declarations are roots too. Walking them in hash order made the first
/// error build-dependent; they must be walked in sorted name order instead.
#[test]
fn validation_reports_the_first_declaration_in_sorted_order() {
    let types = Types::default()
        .register::<RefersA>()
        .register::<RefersB>()
        .register::<RefersC>()
        .register::<RefersD>()
        .register::<RefersE>()
        .register::<RefersF>()
        .register::<RefersG>()
        .register::<RefersH>()
        .register::<RefersI>()
        .register::<RefersJ>()
        .register::<RefersK>()
        .register::<RefersL>();

    for (name, format) in [
        ("Format", &specta_serde::Format as &dyn specta::Format),
        ("PhasesFormat", &specta_serde::PhasesFormat),
    ] {
        let err = Typescript::default()
            .export(&types, format)
            .expect_err("every pair flattens a sequence");

        assert!(
            err.to_string().contains("FirstA.first"),
            "{name}: expected the first declaration in sorted order, got: {err}"
        );
    }
}
