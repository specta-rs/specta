//! A chain of structs that each `#[serde(flatten)]` the next.
//!
//! Lowering a flattened payload rewrites the referenced declaration's body,
//! which lowers *its* flattened payload, so a chain nested one call per link
//! and overflowed the stack.

use specta::{
    Format as _, Type, Types,
    datatype::{DataType, Field, Map, NamedDataType, Primitive, Struct},
};

/// Long enough to overflow the stack before the lowering stopped recursing.
const LENGTH: usize = 500;

/// `Flat0 -> Flat1 -> ... -> Flat{LENGTH-1}`, each struct flattening the next;
/// the last flattens a map, which is a valid flatten target.
fn flatten_chain(length: usize) -> Types {
    let mut types = Types::default();
    let references = (0..length)
        .map(|index| types.declare(NamedDataType::new(format!("Flat{index}"))))
        .collect::<Vec<_>>();

    for (index, reference) in references.iter().enumerate() {
        let next: DataType = references.get(index + 1).map_or_else(
            || Map::new(Primitive::str.into(), Primitive::str.into()).into(),
            |next| next.reference(vec![]).into(),
        );
        let mut field = Field::new(next);
        field.attributes.insert("serde:field:flatten", true);
        types.get_mut(reference).expect("the declaration exists").ty =
            Some(Struct::named().field("next", field).build());
    }

    types
}

fn formats() -> [(&'static str, &'static dyn specta::Format); 2] {
    [
        ("Format", &specta_serde::Format),
        ("PhasesFormat", &specta_serde::PhasesFormat),
    ]
}

#[test]
fn flatten_chain_formats() {
    let types = flatten_chain(LENGTH);

    for (name, format) in formats() {
        let formatted = types
            .format(format)
            .unwrap_or_else(|err| panic!("{name}: the flatten chain must format: {err}"));
        assert_eq!(formatted.named_len(), LENGTH, "{name}");
    }
}
