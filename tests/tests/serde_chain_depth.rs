//! A graph whose declarations form one long chain of named references.
//!
//! `specta-serde` validates each declaration body under the generic
//! environment of its use site, which means following named references.
//! Following a 2,000-declaration chain used to nest one call per link and
//! overflow the stack, in `map_types` and therefore in every exporter.

use std::borrow::Cow;

use specta::{
    Type, Types,
    datatype::{DataType, Field, Generic, GenericDefinition, NamedDataType, Primitive, Struct},
};

const LENGTH: usize = 2_000;

/// `Node0 -> Node1 -> ... -> Node{LENGTH-1}`, each a struct with one field.
fn chain(length: usize) -> Types {
    let mut types = Types::default();
    let references = (0..length)
        .map(|index| types.declare(NamedDataType::new(format!("Node{index}"))))
        .collect::<Vec<_>>();

    for (index, reference) in references.iter().enumerate() {
        let next: DataType = references.get(index + 1).map_or_else(
            || Primitive::str.into(),
            |next| next.reference(vec![]).into(),
        );
        types.get_mut(reference).expect("the declaration exists").ty =
            Some(Struct::named().field("next", Field::new(next)).build());
    }

    types
}

/// The same chain, but every link is generic and passes its own placeholder on,
/// so following a link adds a frame that binds a placeholder rather than a
/// concrete type.
fn generic_chain(length: usize) -> Types {
    let mut types = Types::default();
    let references = (0..length)
        .map(|index| {
            let mut ndt = NamedDataType::new(format!("Gen{index}"));
            ndt.generics = Cow::Owned(vec![GenericDefinition::new(
                format!("P{index}").into(),
                None,
            )]);
            types.declare(ndt)
        })
        .collect::<Vec<_>>();

    for (index, reference) in references.iter().enumerate() {
        let next: DataType = references.get(index + 1).map_or_else(
            || Primitive::str.into(),
            |next| {
                let parameter = Generic::new(format!("P{index}").into());
                next.reference(vec![(
                    Generic::new(format!("P{}", index + 1).into()),
                    parameter.into(),
                )])
                .into()
            },
        );
        types.get_mut(reference).expect("the declaration exists").ty =
            Some(Struct::named().field("next", Field::new(next)).build());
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
fn map_types_handles_a_long_reference_chain() {
    let types = chain(LENGTH);

    for (name, format) in formats() {
        format
            .map_types(&types)
            .unwrap_or_else(|err| panic!("{name}: the chain must format: {err}"));
    }
}

#[test]
fn map_types_handles_a_long_generic_reference_chain() {
    let types = generic_chain(LENGTH);

    for (name, format) in formats() {
        format
            .map_types(&types)
            .unwrap_or_else(|err| panic!("{name}: the generic chain must format: {err}"));
    }
}

#[test]
fn types_format_handles_a_long_reference_chain() {
    let types = chain(LENGTH);

    for (name, format) in formats() {
        let formatted = types
            .format(format)
            .unwrap_or_else(|err| panic!("{name}: the chain must format: {err}"));
        assert_eq!(formatted.named_len(), LENGTH, "{name}");
    }
}

#[test]
fn serde_json_confirms_the_chain_is_ordinary() {
    // Nothing in the chain is unusual to serde: it is plain struct nesting, so
    // a stack overflow there is a specta-serde bug rather than an invalid graph.
    #[derive(serde::Serialize)]
    struct Node {
        next: Option<Box<Node>>,
    }

    let mut node = None;
    for _ in 0..LENGTH {
        node = Some(Box::new(Node { next: node }));
    }

    serde_json::to_string(&node.expect("a node")).expect("the chain serializes");
}
