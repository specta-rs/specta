//! The traversal contract of specta::Format.
//!
//! Every exporter formats through specta::Types::format, so these tests pin the
//! properties an exporter relies on rather than the behaviour of one exporter.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
};

use specta::{
    Format, FormatError, Type, Types,
    datatype::{DataType, GenericDefinition, NamedDataType, Primitive},
};

#[derive(Type)]
#[specta(collect = false)]
struct Item {
    value: u32,
}

#[derive(Type)]
#[specta(collect = false)]
struct Other {
    name: String,
}

#[derive(Type)]
#[specta(collect = false)]
struct Generic<T> {
    value: T,
}

/// A formatter whose collection mapping replaces the graph with one it borrows.
struct BorrowedAlternative {
    graph: Types,
}

impl Format for BorrowedAlternative {
    fn map_types<'a>(&'a self, _: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
        Ok(Cow::Borrowed(&self.graph))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, FormatError> {
        Ok(Cow::Borrowed(dt))
    }
}

/// Reproduced a silent divergence: some exporters discarded a borrowed graph
/// returned by map_types and exported the input instead.
#[test]
fn a_borrowed_replacement_graph_is_honoured() {
    let replacement = Types::default().register::<Other>();
    let formatted = Types::default()
        .format(&BorrowedAlternative { graph: replacement })
        .expect("formatting succeeds");

    assert!(
        formatted.iter_sorted().any(|ndt| ndt.name == "Other"),
        "the graph returned by map_types must be the graph that is rendered"
    );
}

/// specta-effect arrived with its own traversal that rendered the input graph
/// when `map_types` borrowed a replacement. It now formats through
/// `Types::format` like every other exporter.
#[test]
fn effect_renders_a_borrowed_replacement_graph() {
    let replacement = Types::default().register::<Other>();
    let output = specta_effect::Effect::default()
        .export(
            &Types::default().register::<Item>(),
            BorrowedAlternative { graph: replacement },
        )
        .expect("Effect export succeeds");

    assert!(output.contains("OtherSchema"), "{output}");
    assert!(!output.contains("ItemSchema"), "{output}");
}

/// Records every datatype handed to the per-node mapping.
struct Records {
    nodes: RefCell<Vec<DataType>>,
    calls: Cell<usize>,
}

impl Format for Records {
    fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
        Ok(Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, FormatError> {
        self.calls.set(self.calls.get() + 1);
        self.nodes.borrow_mut().push(dt.clone());
        Ok(Cow::Borrowed(dt))
    }
}

#[test]
fn generic_placeholders_are_never_passed_to_the_formatter() {
    // Resolve a concrete instantiation so the declaration is registered.
    let types = Types::default().register::<Generic<u32>>();
    let records = Records {
        nodes: RefCell::default(),
        calls: Cell::new(0),
    };
    let _ = types.format(&records).expect("formatting succeeds");

    let nodes = records.nodes.into_inner();
    assert!(
        !nodes.iter().any(|dt| matches!(dt, DataType::Generic(_))),
        "a formatter must not receive an unsubstituted generic: {nodes:?}"
    );
}

/// A root can be an anonymous type. It must be formatted too, or exporters that
/// render a root without a declaration would render an unformatted shape.
#[test]
fn roots_are_formatted() {
    struct U32AsString;

    impl Format for U32AsString {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            Ok(Cow::Borrowed(types))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            Ok(match dt {
                DataType::Primitive(Primitive::u32) => {
                    Cow::Owned(DataType::Primitive(Primitive::str))
                }
                _ => Cow::Borrowed(dt),
            })
        }
    }

    let types = Types::default().register::<u32>();
    let formatted = types.format(&U32AsString).expect("formatting succeeds");

    assert_eq!(
        formatted.roots().next(),
        Some(&DataType::Primitive(Primitive::str))
    );
}

/// map_type must run exactly once per node: running it twice would let a
/// non-idempotent formatter (a rename, a wrapper) apply twice.
#[test]
fn the_formatter_runs_once_per_node() {
    let types = Types::default().register::<Item>();
    let records = Records {
        nodes: RefCell::default(),
        calls: Cell::new(0),
    };
    let _ = types.format(&records).expect("formatting succeeds");

    // The root reference, the Item declaration body, and its single field.
    assert_eq!(records.calls.get(), 3, "{:?}", records.nodes.borrow());
}

/// A format whose `map_types` finishes declarations is only offered the roots:
/// walking declaration bodies again would repeat work it already did.
#[test]
fn declarations_are_not_walked_when_map_types_formats_them() {
    struct Finished(Records);

    impl Format for Finished {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            self.0.map_types(types)
        }

        fn map_type<'a>(
            &'a self,
            types: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            self.0.map_type(types, dt)
        }

        fn map_types_formats_declarations(&self) -> bool {
            true
        }
    }

    let types = Types::default().register::<Item>();
    let format = Finished(Records {
        nodes: RefCell::default(),
        calls: Cell::new(0),
    });
    let _ = types.format(&format).expect("formatting succeeds");

    // Only the root reference: not the Item declaration body or its field.
    assert_eq!(format.0.calls.get(), 1, "{:?}", format.0.nodes.borrow());
    // The flag reaches the walk through a reference too.
    let _ = types.format(&&format).expect("formatting succeeds");
    assert_eq!(format.0.calls.get(), 2, "{:?}", format.0.nodes.borrow());
}

#[derive(Type)]
#[specta(collect = false)]
struct Leaves {
    values: Vec<u8>,
}

/// A formatter that clones every node but only rewrites one leaf must still
/// reach that leaf. An owned result equal to its input is unchanged.
#[test]
fn an_owned_unchanged_node_is_still_descended_into() {
    struct LeafRewrite;

    impl Format for LeafRewrite {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            Ok(Cow::Owned(types.clone()))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            Ok(Cow::Owned(match dt {
                DataType::Primitive(Primitive::u8) => DataType::Primitive(Primitive::str),
                _ => dt.clone(),
            }))
        }
    }

    let formatted = Types::default()
        .register::<Leaves>()
        .format(&LeafRewrite)
        .expect("formatting succeeds");

    let body = formatted
        .iter_sorted()
        .find(|ndt| ndt.name == "Leaves")
        .and_then(|ndt| ndt.ty.as_ref())
        .expect("Leaves is exported");
    let DataType::Struct(data) = body else {
        panic!("expected a struct, got {body:?}");
    };
    let specta::datatype::Fields::Named(named) = &data.fields else {
        panic!("expected named fields");
    };
    let field = named
        .fields
        .iter()
        .find(|(name, _)| name == "values")
        .and_then(|(_, field)| field.ty.as_ref())
        .expect("values field");
    let DataType::List(list) = inline_datatype(field) else {
        panic!("expected a list, got {field:?}");
    };
    assert_eq!(*list.ty, DataType::Primitive(Primitive::str));
}

/// A formatter that rewrites a whole subtree owns its result; the traversal
/// must not format the result again.
#[test]
fn an_owned_changed_node_is_not_formatted_again() {
    struct SubtreeRewrite;

    impl Format for SubtreeRewrite {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            Ok(Cow::Owned(types.clone()))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            let mut dt = dt.clone();
            rewrite_leaves(&mut dt);
            Ok(Cow::Owned(dt))
        }
    }

    fn rewrite_leaves(dt: &mut DataType) {
        match dt {
            DataType::Primitive(Primitive::u8) => *dt = DataType::Primitive(Primitive::str),
            DataType::Primitive(Primitive::str) => *dt = DataType::Primitive(Primitive::bool),
            DataType::Struct(data) => {
                if let specta::datatype::Fields::Named(named) = &mut data.fields {
                    for (_, field) in &mut named.fields {
                        if let Some(ty) = &mut field.ty {
                            rewrite_leaves(ty);
                        }
                    }
                }
            }
            DataType::List(list) => rewrite_leaves(&mut list.ty),
            _ => {}
        }
    }

    let formatted = Types::default()
        .register::<Leaves>()
        .format(&SubtreeRewrite)
        .expect("formatting succeeds");

    let body = formatted
        .iter_sorted()
        .find(|ndt| ndt.name == "Leaves")
        .and_then(|ndt| ndt.ty.as_ref())
        .expect("Leaves is exported");
    let DataType::Struct(data) = body else {
        panic!("expected a struct, got {body:?}");
    };
    let specta::datatype::Fields::Named(named) = &data.fields else {
        panic!("expected named fields");
    };
    let field = named
        .fields
        .iter()
        .find(|(name, _)| name == "values")
        .and_then(|(_, field)| field.ty.as_ref())
        .expect("values field");
    let DataType::List(list) = inline_datatype(field) else {
        panic!("expected a list, got {field:?}");
    };
    assert_eq!(
        *list.ty,
        DataType::Primitive(Primitive::str),
        "the formatter's rewritten subtree was formatted a second time"
    );
}

/// Returning `Owned(dt.clone())` for every node is the common formatter
/// pattern, and an owned clone equal to its input is unchanged. The traversal
/// must keep borrowing such a node: treating it as changed clones every parent
/// and rewrites a declaration body with an equal copy.
/// https://github.com/specta-rs/specta/pull/645
#[test]
fn an_owned_equal_node_keeps_its_declaration_body() {
    struct OwnedPassthrough {
        bodies: RefCell<Vec<*const ()>>,
    }

    impl Format for OwnedPassthrough {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            Ok(Cow::Owned(types.clone()))
        }

        fn map_type<'a>(
            &'a self,
            types: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            // Record the body's heap-allocated fields. Formatting the mapped
            // graph in place leaves a body it does not replace untouched, but
            // replacing it with an equal clone allocates a new vector.
            if types.is_declaration_body(dt)
                && let DataType::Struct(data) = dt
                && let specta::datatype::Fields::Named(fields) = &data.fields
            {
                self.bodies.borrow_mut().push(fields.fields.as_ptr().cast());
            }
            Ok(Cow::Owned(dt.clone()))
        }
    }

    let formatter = OwnedPassthrough {
        bodies: RefCell::default(),
    };
    let formatted = Types::default()
        .register::<Leaves>()
        .format(&formatter)
        .expect("formatting succeeds");

    let body = formatted
        .iter_sorted()
        .find(|ndt| ndt.name == "Leaves")
        .and_then(|ndt| ndt.ty.as_ref())
        .expect("Leaves is exported");
    let DataType::Struct(data) = body else {
        panic!("expected a struct, got {body:?}");
    };
    let specta::datatype::Fields::Named(fields) = &data.fields else {
        panic!("expected named fields");
    };
    let bodies = formatter.bodies.into_inner();
    assert_eq!(bodies.len(), 1, "the declaration body is formatted once");
    assert_eq!(
        fields.fields.as_ptr().cast::<()>(),
        bodies[0],
        "an unchanged declaration body must not be replaced with an equal copy"
    );
}

/// Unwraps the inline reference a passthrough container such as Vec produces.
fn inline_datatype(ty: &DataType) -> &DataType {
    if let DataType::Reference(specta::datatype::Reference::Named(reference)) = ty
        && let specta::datatype::NamedReferenceType::Inline { dt, .. } = &reference.inner
    {
        return dt;
    }
    ty
}

/// A generic default is formatted like any other datatype, rather than being
/// rendered as written.
#[test]
fn generic_defaults_are_formatted() {
    struct U32AsString;

    impl Format for U32AsString {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            Ok(Cow::Owned(types.clone()))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            Ok(Cow::Owned(match dt {
                DataType::Primitive(Primitive::u32) => DataType::Primitive(Primitive::str),
                dt => dt.clone(),
            }))
        }
    }

    let mut types = Types::default();
    let mut ndt = NamedDataType::new("Defaulted");
    ndt.generics = vec![GenericDefinition::new(
        "T".into(),
        Some(Primitive::u32.into()),
    )]
    .into();
    ndt.ty = Some(specta::datatype::Generic::new("T".into()).into());
    types.declare(ndt);

    let formatted = types.format(&U32AsString).expect("formatting succeeds");

    let declaration = formatted
        .iter_sorted()
        .find(|ndt| ndt.name == "Defaulted")
        .expect("Defaulted is exported");
    assert_eq!(
        declaration.generics[0].default,
        Some(DataType::Primitive(Primitive::str))
    );
}

/// A failure in a generic default names the declaration it belongs to, as a
/// failure in its body does.
/// https://github.com/specta-rs/specta/pull/645
#[test]
fn a_generic_default_error_names_its_declaration() {
    struct RejectI8;

    impl Format for RejectI8 {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            Ok(Cow::Borrowed(types))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            match dt {
                DataType::Primitive(Primitive::i8) => Err("i8 is rejected".into()),
                dt => Ok(Cow::Borrowed(dt)),
            }
        }
    }

    let mut types = Types::default();
    let mut ndt = NamedDataType::new("Defaulted");
    ndt.generics = vec![GenericDefinition::new(
        "T".into(),
        Some(Primitive::i8.into()),
    )]
    .into();
    ndt.ty = Some(specta::datatype::Generic::new("T".into()).into());
    types.declare(ndt);

    let err = types
        .format(&RejectI8)
        .expect_err("the default is rejected");
    assert_eq!(
        err.to_string(),
        "while formatting tests::tests::format_contract::Defaulted<T> default: i8 is rejected"
    );
}

/// Rejects `i8` wherever it appears, so the walk has to report where it was.
struct RejectI8Paths;

impl Format for RejectI8Paths {
    fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
        Ok(Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, FormatError> {
        match dt {
            DataType::Primitive(Primitive::i8) => Err("i8 is rejected".into()),
            dt => Ok(Cow::Borrowed(dt)),
        }
    }
}

fn path_error<T: std::fmt::Debug>(result: Result<T, FormatError>) -> String {
    result.expect_err("i8 is rejected").to_string()
}

#[derive(Type)]
#[specta(collect = false)]
struct FieldPath {
    field: i8,
}

#[test]
fn a_field_error_names_the_declaration_and_field() {
    let types = Types::default().register::<FieldPath>();
    assert_eq!(
        path_error(types.format(&RejectI8Paths)),
        "while formatting test::format_contract::FieldPath.field: i8 is rejected"
    );
}

#[derive(Type)]
#[specta(collect = false)]
struct ListItemPath {
    items: Vec<i8>,
}

#[test]
fn a_list_item_error_names_the_declaration_and_item() {
    let types = Types::default().register::<ListItemPath>();
    assert_eq!(
        path_error(types.format(&RejectI8Paths)),
        "while formatting test::format_contract::ListItemPath.items.<list_item>: i8 is rejected"
    );
}

#[derive(Type)]
#[specta(collect = false)]
enum VariantFieldPath {
    Variant { field: i8 },
}

#[test]
fn a_variant_field_error_names_the_declaration_and_field() {
    let types = Types::default().register::<VariantFieldPath>();
    assert_eq!(
        path_error(types.format(&RejectI8Paths)),
        "while formatting test::format_contract::VariantFieldPath.Variant.field: i8 is rejected"
    );
}

/// A formatter may borrow a replacement node instead of cloning `dt`, so a
/// borrowed result that differs is a changed result too: the traversal must not
/// descend into `dt` and overwrite (or ignore) the replacement.
#[test]
fn a_borrowed_changed_node_is_not_descended_into() {
    struct BorrowedReplacement {
        replacement: DataType,
    }

    impl Format for BorrowedReplacement {
        fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
            Ok(Cow::Borrowed(types))
        }

        fn map_type<'a>(
            &'a self,
            _: &'a Types,
            dt: &'a DataType,
        ) -> Result<Cow<'a, DataType>, FormatError> {
            Ok(match dt {
                DataType::List(_) => Cow::Borrowed(&self.replacement),
                _ => Cow::Borrowed(dt),
            })
        }
    }

    let formatted = Types::default()
        .register::<Leaves>()
        .format(&BorrowedReplacement {
            replacement: DataType::List(specta::datatype::List::new(DataType::Primitive(
                Primitive::str,
            ))),
        })
        .expect("formatting succeeds");

    let body = formatted
        .iter_sorted()
        .find(|ndt| ndt.name == "Leaves")
        .and_then(|ndt| ndt.ty.as_ref())
        .expect("Leaves is exported");
    let DataType::Struct(data) = body else {
        panic!("expected a struct, got {body:?}");
    };
    let specta::datatype::Fields::Named(named) = &data.fields else {
        panic!("expected named fields");
    };
    let field = named
        .fields
        .iter()
        .find(|(name, _)| name == "values")
        .and_then(|(_, field)| field.ty.as_ref())
        .expect("values field");
    let DataType::List(list) = inline_datatype(field) else {
        panic!("expected a list, got {field:?}");
    };
    assert_eq!(
        *list.ty,
        DataType::Primitive(Primitive::str),
        "the borrowed replacement's element must be kept as-is"
    );
}
