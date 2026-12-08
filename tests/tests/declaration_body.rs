use specta::{
    Types,
    datatype::{DataType, NamedDataType, Primitive},
};

fn body(types: &Types, name: &str) -> DataType {
    types
        .iter_unsorted()
        .find(|ndt| ndt.name == name)
        .and_then(|ndt| ndt.ty.clone())
        .expect("declaration has a body")
}

fn body_ref<'a>(types: &'a Types, name: &str) -> &'a DataType {
    types
        .iter_unsorted()
        .find(|ndt| ndt.name == name)
        .and_then(|ndt| ndt.ty.as_ref())
        .expect("declaration has a body")
}

fn declared(name: &'static str, ty: Option<DataType>) -> NamedDataType {
    let mut ndt = NamedDataType::new(name);
    ndt.ty = ty;
    ndt
}

#[test]
fn bodies_are_recognised_by_address_only() {
    let mut types = Types::default();
    types.declare(declared("A", Some(Primitive::str.into())));

    assert!(types.is_declaration_body(body_ref(&types, "A")));
    // An equal datatype stored elsewhere is not the body.
    assert!(!types.is_declaration_body(&body(&types, "A")));
}

#[test]
fn the_index_follows_mutations() {
    let mut types = Types::default();
    let a = types.declare(declared("A", None));

    // Build the index while `A` has no body.
    let stray = DataType::from(Primitive::bool);
    assert!(!types.is_declaration_body(&stray));

    // A body added afterwards is found.
    types.get_mut(&a).expect("declared").ty = Some(Primitive::str.into());
    assert!(types.is_declaration_body(body_ref(&types, "A")));

    // A declaration added afterwards is found.
    types.declare(declared("B", Some(Primitive::u8.into())));
    assert!(types.is_declaration_body(body_ref(&types, "B")));

    // Replacing every declaration moves the bodies into new allocations.
    let types = types.map(|mut ndt| {
        ndt.docs = "moved".into();
        ndt
    });
    assert!(types.is_declaration_body(body_ref(&types, "A")));
    assert!(types.is_declaration_body(body_ref(&types, "B")));
}

#[test]
fn a_clone_indexes_its_own_bodies() {
    let mut types = Types::default();
    types.declare(declared("A", Some(Primitive::str.into())));
    assert!(types.is_declaration_body(body_ref(&types, "A")));

    let cloned = types.clone();
    assert!(cloned.is_declaration_body(body_ref(&cloned, "A")));
    assert!(!cloned.is_declaration_body(body_ref(&types, "A")));
    assert!(!types.is_declaration_body(body_ref(&cloned, "A")));
}
