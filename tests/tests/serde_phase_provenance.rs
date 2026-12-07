use serde::Serialize;
use specta::{
    Format as _, Type, Types,
    datatype::{DataType, Reference},
};

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum LegitimatePhaseNames {
    Serialize(String),
    Deserialize(bool),
}

#[test]
fn user_enums_that_look_like_phase_wrappers_are_preserved() {
    let mut types = Types::default();
    let dt = LegitimatePhaseNames::definition(&mut types);
    let resolved = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("the enum should format")
        .into_owned();

    let selected =
        specta_serde::select_phase_datatype(&dt, &resolved, specta_serde::Phase::Serialize);
    let DataType::Reference(Reference::Named(reference)) = selected else {
        panic!("the user's enum must not be treated as a generated phase wrapper");
    };
    assert_eq!(
        resolved.get(&reference).map(|ndt| ndt.name.as_ref()),
        Some("LegitimatePhaseNames")
    );
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
struct GenericPhaseItem<T> {
    value: Option<T>,
}

#[test]
fn phase_selection_keeps_concrete_generic_arguments() {
    let mut types = Types::default();
    let dt = GenericPhaseItem::<String>::definition(&mut types);
    let resolved = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("the generic type should format")
        .into_owned();

    let selected =
        specta_serde::select_phase_datatype(&dt, &resolved, specta_serde::Phase::Serialize);
    let DataType::Reference(Reference::Named(reference)) = selected else {
        panic!("expected a named phase projection");
    };
    let specta::datatype::NamedReferenceType::Reference { generics, .. } = reference.inner else {
        panic!("expected a reference projection");
    };
    let argument = generics
        .first()
        .map(|(_, dt)| dt)
        .expect("the projection should keep its generic argument");
    assert!(
        !matches!(argument, DataType::Generic(_)),
        "selection leaked the declaration's placeholder: {argument:?}"
    );
    assert_eq!(
        argument,
        &<String as Type>::definition(&mut Types::default())
    );
}

mod same_name_a {
    #[derive(specta::Type)]
    pub struct Item {
        pub left: Option<String>,
    }
}

mod same_name_b {
    #[derive(specta::Type)]
    pub struct Item {
        pub right: Option<bool>,
    }
}

#[test]
fn generated_phase_bodies_are_updated_by_identity() {
    let types = Types::default()
        .register::<same_name_a::Item>()
        .register::<same_name_b::Item>();
    let resolved = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("same-named types in different modules should format")
        .into_owned();

    let fields = resolved
        .iter_unsorted()
        .filter(|ndt| ndt.name == "Item_Serialize")
        .map(|ndt| {
            let Some(DataType::Struct(structure)) = &ndt.ty else {
                panic!("the generated phase type should be a struct");
            };
            let specta::datatype::Fields::Named(fields) = &structure.fields else {
                panic!("the generated phase type should have named fields");
            };
            (ndt.module_path.to_string(), fields.fields[0].0.to_string())
        })
        .collect::<std::collections::HashMap<_, _>>();

    assert_eq!(fields.len(), 2, "both module-scoped types should survive");
    assert_eq!(
        fields
            .iter()
            .find(|(module, _)| module.ends_with("same_name_a"))
            .map(|(_, field)| field.as_str()),
        Some("left")
    );
    assert_eq!(
        fields
            .iter()
            .find(|(module, _)| module.ends_with("same_name_b"))
            .map(|(_, field)| field.as_str()),
        Some("right")
    );
}

#[derive(Type, Serialize, serde::Deserialize)]
#[specta(collect = false)]
struct SplitBySkip {
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
}

// `PhasesFormat::map_type` returns a split declaration's wrapper body as is,
// whether it's handed the body from the graph or an equal copy of it.
#[test]
fn map_type_keeps_registered_phase_wrappers() {
    let mut types = Types::default();
    let DataType::Reference(Reference::Named(reference)) = SplitBySkip::definition(&mut types)
    else {
        panic!("expected a named reference");
    };
    let mapped = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("the struct should format");
    let wrapper = mapped
        .get(&reference)
        .and_then(|ndt| ndt.ty.as_ref())
        .expect("the split declaration keeps a body");
    assert!(
        matches!(wrapper, DataType::Enum(_)),
        "the declaration should be split: {wrapper:?}"
    );

    for dt in [wrapper, &wrapper.clone()] {
        let result = specta_serde::PhasesFormat
            .map_type(&mapped, dt)
            .expect("the wrapper should map");
        assert_eq!(result.as_ref(), wrapper);
    }
}

#[derive(Type, Serialize, serde::Deserialize)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase")]
struct SharedRenamed {
    some_value: String,
}

// Mapping this formatted body again strips its rename attributes, so
// `map_type` only returns it unchanged by recognising it as a declaration,
// which for a copy means comparing it with every body.
#[test]
fn map_type_keeps_copies_of_registered_bodies() {
    let mut types = Types::default();
    let DataType::Reference(Reference::Named(reference)) = SharedRenamed::definition(&mut types)
    else {
        panic!("expected a named reference");
    };
    let mapped = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("the struct should format");
    let body = mapped
        .get(&reference)
        .and_then(|ndt| ndt.ty.clone())
        .expect("the declaration keeps a body");

    let result = specta_serde::PhasesFormat
        .map_type(&mapped, &body)
        .expect("the body should map");
    assert_eq!(result.as_ref(), &body);
}

#[derive(Clone, Type, Serialize)]
#[specta(collect = false)]
#[serde(into = "Vec<T>")]
struct GenericConversion<T: Clone> {
    value: T,
}

impl<T: Clone> From<GenericConversion<T>> for Vec<T> {
    fn from(value: GenericConversion<T>) -> Self {
        vec![value.value]
    }
}

// A body whose own mapping *changes* it is still a registered body. The
// serialize twin carries the converted shape (`Vec<T>`), while the deserialize
// twin keeps the struct - with the serialize-only `into` attribute still on it -
// so mapping that body again under the serialize phase would replace it. The
// body check is what keeps the deserialize shape.
#[test]
fn map_type_keeps_a_body_its_own_mapping_would_change() {
    let types = Types::default().register::<GenericConversion<String>>();
    let mapped = specta_serde::PhasesFormat
        .map_types(&types)
        .expect("the conversion should format")
        .into_owned();

    let body = mapped
        .iter_unsorted()
        .find(|ndt| ndt.name == "GenericConversion_Deserialize")
        .and_then(|ndt| ndt.ty.as_ref())
        .expect("the deserialize twin keeps a body");

    let result = specta_serde::PhasesFormat
        .map_type(&mapped, body)
        .expect("the body should map");
    assert_eq!(
        result.as_ref(),
        body,
        "the deserialize twin must keep its own shape"
    );
}
