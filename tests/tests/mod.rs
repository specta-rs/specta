//! We register a single entrypoint so all tests are compiled into a single binary.
#![allow(unused_parens, unused_variables, dead_code, unused_mut)]

macro_rules! register {
    ($types:expr, $dts:expr; $($ty:ty),* $(,)?) => {{
        $(
            {
                let ty = <$ty as specta::Type>::definition(&mut $types);
                $dts.push((stringify!($ty), ty));
            }
        )*
    }};
}

mod attributes;
mod bound;
mod bound_nested;
mod builtin_wire_mappings;
mod core_type_impls;
mod csharp;
mod declaration_body;
mod declaration_identity;
mod definition_reuse;
mod duplicate_names;
mod effect;
mod errors;
mod format_consistency;
mod format_contract;
mod format_fragments;
mod go;
mod java;
mod jsdoc;
mod jsdoc_typecheck;
mod jsonschema;
mod kotlin;
mod layouts;
mod legacy_impls;
mod macro_deprecated_lints;
mod macro_doc_attrs;
mod macro_generic_variant_override;
mod macro_repr_transparent_enum;
mod macro_structured_deprecated;
mod macro_thiserror_attrs;
mod maybe_undefined;
mod openapi;
mod python;
mod references;
mod repr_transparent;
mod rust;
mod semantic;
mod serde_chain_depth;
mod serde_container_rename;
mod serde_conversions;
mod serde_default_phases;
mod serde_deserialize_keys;
mod serde_empty_payloads;
mod serde_enum_rewrite;
mod serde_enum_variant_flatten;
mod serde_flatten_chain;
mod serde_flatten_external_enum;
mod serde_flatten_generic;
mod serde_flatten_option;
mod serde_format_fragments;
mod serde_identifiers;
mod serde_internal_tag_payloads;
mod serde_option_unified;
mod serde_other;
mod serde_phase_provenance;
mod serde_unified_asymmetry;
mod serde_unknown_attrs;
mod serde_untagged_unit;
mod serde_validate_coverage;
mod serde_validate_recursion;
mod serde_validation_cache;
mod serde_validation_order;
mod serde_validation_paths;
mod serde_variant_payload_keys;
mod swift;
mod types;
mod typescript;
mod typescript_alias_analysis;
mod typescript_precedence;
mod utils;
mod valibot;
mod zod;

pub use types::{types, types_phased};
pub use utils::fs_to_string;

#[test]
fn compile_errors() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/macro/associated_items.rs");
    t.compile_fail("tests/macro/compile_error.rs");
    t.compile_fail("tests/macro/deprecated_type_override.rs");
}
