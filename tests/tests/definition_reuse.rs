//! A completed declaration must resolve to the same datatype every time, and a
//! repeated resolution must not add entries to the collection.
//!
//! Downstream collectors call `T::definition(&mut types)` once per command
//! argument and result, so the same type is resolved many times into one
//! `Types`. The optimisations that reuse a completed declaration are only
//! allowed to change the cost, never the result.

use std::collections::HashMap;

use specta::{
    Type, Types,
    datatype::{DataType, Generic, NamedReferenceType, Reference},
};

#[derive(Type)]
struct UserId(u32);

#[derive(Type)]
struct User {
    id: UserId,
    name: String,
    tags: Vec<String>,
}

#[derive(Type)]
struct Page<T> {
    items: Vec<T>,
    total: u32,
}

#[derive(Type)]
struct Tagged<T, M> {
    value: T,
    meta: M,
}

#[derive(Type)]
struct Pair<A, B> {
    first: Page<A>,
    second: Page<B>,
}

#[derive(Type)]
#[allow(dead_code)]
enum AppError {
    Missing,
    Bad(String),
}

#[derive(Type)]
struct Node {
    children: Vec<Node>,
}

#[derive(Type)]
#[specta(inline)]
struct InlinedUser {
    id: UserId,
    name: String,
}

fn resolved<T: Type + ?Sized>(types: &mut Types) -> DataType {
    T::definition(types)
}

fn collection_snapshot(types: &Types) -> Vec<String> {
    types.iter_sorted().map(|ndt| format!("{ndt:?}")).collect()
}

#[test]
fn repeated_resolution_produces_the_same_datatype() {
    let mut types = Types::default();

    macro_rules! check {
        ($($ty:ty),* $(,)?) => {
            $(
                let first = resolved::<$ty>(&mut types);
                for _ in 0..5 {
                    assert_eq!(
                        resolved::<$ty>(&mut types),
                        first,
                        concat!("repeated resolution of ", stringify!($ty), " changed"),
                    );
                }
            )*
        };
    }

    check!(
        UserId,
        User,
        Page<User>,
        Page<UserId>,
        Tagged<UserId, Vec<String>>,
        Option<User>,
        Vec<String>,
        HashMap<String, User>,
        Result<Page<User>, AppError>,
        Node,
        InlinedUser,
    );
}

#[test]
fn repeated_resolution_does_not_change_the_collection() {
    let mut types = Types::default();

    // Register the whole graph first, including both Page instantiations.
    let _ = resolved::<User>(&mut types);
    let _ = resolved::<Pair<User, UserId>>(&mut types);
    let _ = resolved::<Node>(&mut types);
    let _ = resolved::<InlinedUser>(&mut types);

    let names = types.named_len();
    let before = collection_snapshot(&types);

    for _ in 0..10 {
        let _ = resolved::<User>(&mut types);
        let _ = resolved::<Pair<User, UserId>>(&mut types);
        let _ = resolved::<Node>(&mut types);
        let _ = resolved::<InlinedUser>(&mut types);
        let _ = resolved::<Page<User>>(&mut types);
        let _ = resolved::<Page<UserId>>(&mut types);
    }

    assert_eq!(types.named_len(), names);
    assert_eq!(collection_snapshot(&types), before);
}

/// A generic declaration that resolves two instantiations of one nested
/// declaration relies on the generic-substitution cursor returning to the
/// position the parameter resolution left it. A repeat that skipped that
/// bookkeeping would hand the second field the first field's argument.
#[test]
fn repeated_generic_resolution_keeps_the_fields_aligned() {
    let mut types = Types::default();

    fn page_argument(data_type: &DataType) -> DataType {
        let DataType::Reference(Reference::Named(reference)) = data_type else {
            panic!("expected a named reference, got {data_type:?}");
        };
        let NamedReferenceType::Reference { generics, .. } = &reference.inner else {
            panic!("expected a plain reference");
        };
        assert_eq!(generics.len(), 1);
        generics[0].1.clone()
    }

    let first = resolved::<Pair<User, UserId>>(&mut types);

    // The canonical body of `Pair` resolves both `Page<A>` and `Page<B>`, so
    // the instantiated types must not be baked into it.
    let pair = types
        .iter_sorted()
        .find(|ndt| ndt.name == "Pair")
        .expect("Pair is declared");
    let DataType::Struct(pair) = pair.ty.as_ref().expect("Pair has a body") else {
        panic!("expected a struct");
    };
    let specta::datatype::Fields::Named(fields) = &pair.fields else {
        panic!("expected named fields");
    };
    assert_eq!(
        page_argument(fields.fields[0].1.ty.as_ref().expect("field type")),
        DataType::Generic(Generic::new("A".into())),
    );
    assert_eq!(
        page_argument(fields.fields[1].1.ty.as_ref().expect("field type")),
        DataType::Generic(Generic::new("B".into())),
    );

    for _ in 0..5 {
        assert_eq!(resolved::<Pair<User, UserId>>(&mut types), first);
    }
}

#[derive(Type)]
#[specta(inline)]
struct RecursiveInline {
    next: Option<Box<RecursiveInline>>,
}

#[derive(Type)]
#[specta(inline)]
struct MutualA {
    b: Option<Box<MutualB>>,
}

#[derive(Type)]
#[specta(inline)]
struct MutualB {
    a: Option<Box<MutualA>>,
}

/// An inline expansion that reports a cycle must never be cached as
/// non-recursive: the recursive reference is part of the datatype it returns.
#[test]
fn recursive_inline_resolution_is_stable() {
    let mut types = Types::default();

    let first = resolved::<RecursiveInline>(&mut types);
    for _ in 0..5 {
        assert_eq!(resolved::<RecursiveInline>(&mut types), first);
    }

    // The cycle is still reported, not silently unrolled.
    assert!(
        format!("{first:?}").contains("Recursive"),
        "expected a recursive reference, got {first:?}"
    );
}

/// A mutual cycle is only detected in the nested build. The enclosing build
/// must not cache its own use site as non-recursive, or a later expansion
/// would omit a frame the cycle description needs.
#[test]
fn mutual_inline_resolution_is_stable() {
    let mut types = Types::default();

    let first_a = resolved::<MutualA>(&mut types);
    let first_b = resolved::<MutualB>(&mut types);
    for _ in 0..5 {
        assert_eq!(resolved::<MutualA>(&mut types), first_a);
        assert_eq!(resolved::<MutualB>(&mut types), first_b);
    }

    assert!(format!("{first_a:?}").contains("Recursive"));
    assert!(format!("{first_b:?}").contains("Recursive"));
}
