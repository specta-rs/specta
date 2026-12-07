// Regression tests for https://github.com/specta-rs/specta/pull/517:
// `validate_internally_tag_enum_datatype` (specta-serde/src/validate.rs)
// recursed through named references without a visited set, so a self- or
// mutually-recursive untagged enum used as an internally-tagged enum's
// payload hung the export forever. serde_json serializes these shapes fine
// at runtime, so the export must succeed rather than error.
//
// Fixing the hang exposed a follow-up bug flagged on that same PR
// (https://github.com/specta-rs/specta/pull/517#discussion_r3584346217):
// once the export stopped hanging, it produced TypeScript that `tsc`
// rejects with TS2456 ("Type alias circularly references itself"), e.g.
// `export type Rec = Rec | { [key in string]: string };`. `Rec::A` is a
// `#[serde(untagged)]` newtype variant, so it adds no wire structure - every
// finite `Rec` value is, at the wire level, exactly a `Rec::B` map value.
// The fix collapses such alias-transparent self/mutual references out of
// the union instead of emitting an illegal alias. See
// `collapse_untagged_alias_cycle` in `specta-typescript/src/primitives.rs`.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;
use specta::{Type, Types};
use specta_typescript::Typescript;

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum Rec {
    A(Box<Rec>),
    B(HashMap<String, String>),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(tag = "t")]
enum TagRec {
    X(Rec),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum RecA {
    A(Box<RecB>),
    Terminal(HashMap<String, String>),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum RecB {
    B(Box<RecA>),
    Terminal(HashMap<String, String>),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(tag = "t")]
enum TagMutual {
    Y(RecA),
}

/// Legitimate recursion through object structure, which TypeScript has no
/// trouble with (`type Tree = { children: Tree[] }`) because array/object
/// types defer resolution instead of eagerly inlining. Exporting this must
/// not change: it doesn't go through any alias-transparent hop at all.
#[derive(Type, Serialize)]
#[specta(collect = false)]
struct Tree {
    children: Vec<Tree>,
}

/// An untagged enum whose newtype variant references a *different*
/// recursive type (`Tree`) non-cyclically - `Tree` never refers back to
/// `WrapsTree`, so no alias-transparent cycle exists and this must render
/// exactly as before (a plain reference to `Tree` in the union).
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum WrapsTree {
    Node(Box<Tree>),
    Leaf(u32),
}

/// Runs `f` on a background thread, panicking if it doesn't finish within
/// `timeout`, so a recursion regression fails the test instead of hanging
/// CI. The thread is leaked on timeout; the process exits shortly after.
fn with_timeout<T: Send + 'static>(timeout: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(timeout)
        .expect("operation timed out - likely an infinite recursion regression")
}

#[test]
fn serde_json_confirms_self_recursive_variant_serializes_fine() {
    let mut map = HashMap::new();
    map.insert("k".to_string(), "v".to_string());
    let value = TagRec::X(Rec::B(map));

    let json = serde_json::to_string(&value).expect("serde_json should serialize this fine");
    assert_eq!(json, r#"{"t":"X","k":"v"}"#);
}

#[test]
fn serde_json_confirms_mutually_recursive_variant_serializes_fine() {
    let mut map = HashMap::new();
    map.insert("k".to_string(), "v".to_string());
    let value = TagMutual::Y(RecA::Terminal(map));

    let json = serde_json::to_string(&value).expect("serde_json should serialize this fine");
    assert_eq!(json, r#"{"t":"Y","k":"v"}"#);
}

#[test]
fn self_recursive_untagged_enum_inside_internal_tag_does_not_hang() {
    let ts = with_timeout(Duration::from_secs(10), || {
        Typescript::default().export(&Types::default().register::<TagRec>(), specta_serde::Format)
    })
    .expect("export should succeed - serde_json serializes this fine at runtime");

    insta::assert_snapshot!("serde-validate-recursion-self-recursive-typescript", ts);
}

#[test]
fn mutually_recursive_untagged_enums_inside_internal_tag_does_not_hang() {
    let ts = with_timeout(Duration::from_secs(10), || {
        Typescript::default().export(
            &Types::default().register::<TagMutual>(),
            specta_serde::Format,
        )
    })
    .expect("export should succeed - serde_json serializes this fine at runtime");

    insta::assert_snapshot!("serde-validate-recursion-mutually-recursive-typescript", ts);
}

/// `Rec::A(Box<Rec>)` used to make `Rec`'s own alias directly reference
/// itself in a union member (`export type Rec = Rec | ...;`), which `tsc`
/// rejects with TS2456. Every finite `Rec` value bottoms out at `Rec::B`
/// (untagged newtype variants add no wire structure), so the direct
/// self-reference is a fixpoint identity and can be dropped: `Rec`'s real
/// wire type is exactly the map type.
#[test]
fn self_recursive_untagged_enum_collapses_to_non_recursive_branch() {
    let ts = Typescript::default()
        .export(&Types::default().register::<Rec>(), specta_serde::Format)
        .expect("export should succeed");

    assert_eq!(
        ts.trim_start_matches(
            "// This file has been generated by Specta. Do not edit this file manually.\n"
        )
        .trim(),
        "export type Rec = { [key in string]: string };"
    );
    assert!(
        !ts.contains("Rec | "),
        "Rec's own alias must not reference itself: {ts}"
    );
}

/// Same as above but for a *mutual* 2-cycle: `RecA` and `RecB` each wrap a
/// `Box` of the other, so naively rendering `RecA` produces `export type
/// RecA = RecB | map;` and `RecB` produces `export type RecB = RecA |
/// map;` - a circular alias pair `tsc` also rejects with TS2456. Both
/// `RecA` and `RecB` bottom out at the same terminal map type, so both
/// collapse to it, exactly like the self-recursive case.
#[test]
fn mutually_recursive_untagged_enums_collapse_to_non_recursive_branch() {
    // `RecA` and `RecB` reference each other, so registering either one
    // pulls in both - assert on each type's own alias line rather than the
    // whole output, since both `export type ... = ...;` statements are
    // present in both exports.
    let ts = Typescript::default()
        .export(&Types::default().register::<RecA>(), specta_serde::Format)
        .expect("export should succeed");

    assert!(
        ts.contains("export type RecA = { [key in string]: string };"),
        "RecA should collapse to the terminal map type: {ts}"
    );
    assert!(
        !ts.contains("RecA = RecB") && !ts.contains("RecB | "),
        "RecA's own alias must not reference RecB, directly or otherwise: {ts}"
    );

    let ts = Typescript::default()
        .export(&Types::default().register::<RecB>(), specta_serde::Format)
        .expect("export should succeed");

    assert!(
        ts.contains("export type RecB = { [key in string]: string };"),
        "RecB should collapse to the terminal map type: {ts}"
    );
    assert!(
        !ts.contains("RecB = RecA") && !ts.contains("RecA | "),
        "RecB's own alias must not reference RecA, directly or otherwise: {ts}"
    );
}

/// Legitimate recursion through object structure must not be affected by
/// the untagged-alias-cycle collapse: `Tree` isn't an enum at all, so
/// `collapse_untagged_alias_cycle` bails out immediately, and the existing
/// `{ children: Tree[] }` rendering (already legal TypeScript) is
/// untouched.
#[test]
fn struct_object_recursion_is_unaffected() {
    let ts = Typescript::default()
        .export(&Types::default().register::<Tree>(), specta_serde::Format)
        .expect("export should succeed");

    insta::assert_snapshot!("serde-validate-recursion-tree-object-recursion", ts);
}

/// An untagged enum referencing a *different* recursive type non-cyclically
/// must also be unaffected: `WrapsTree -> Tree` is a real edge in the
/// alias-transparent graph, but `Tree` never points back to `WrapsTree`, so
/// there's no cycle and `WrapsTree` keeps referencing `Tree` by name.
#[test]
fn untagged_enum_referencing_different_recursive_type_non_cyclically_is_unaffected() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<WrapsTree>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    insta::assert_snapshot!("serde-validate-recursion-wraps-tree-non-cyclic", ts);
}

/// Shorthand for the exports below, which all register a single root type.
fn export<T: Type>() -> String {
    Typescript::default()
        .export(&Types::default().register::<T>(), specta_serde::Format)
        .expect("export should succeed")
}

/// A mutual cycle where the two members have *different* terminal branches.
/// A `DiffA` value can be `DiffA::A(Box<DiffB::B(42)>)`, whose wire value is
/// just `42`, so `DiffA`'s static type must include `DiffB`'s terminals too:
/// both aliases collapse to the union of *all* terminals in the cycle, each
/// listing its own terminals first (merge order is discovery order, so the
/// output is deterministic).
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum DiffA {
    A(Box<DiffB>),
    B(HashMap<String, String>),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum DiffB {
    A(Box<DiffA>),
    B(u32),
}

#[test]
fn mutual_cycle_with_different_terminals_merges_all_terminals() {
    // serde ground truth: a `DiffA` value's wire form can be a bare number.
    let json = serde_json::to_string(&DiffA::A(Box::new(DiffB::B(42)))).unwrap();
    assert_eq!(json, "42");

    let ts = export::<DiffA>();
    assert!(
        ts.contains("export type DiffA = { [key in string]: string } | number;"),
        "DiffA must union its own terminal with DiffB's: {ts}"
    );
    assert!(
        ts.contains("export type DiffB = number | { [key in string]: string };"),
        "DiffB must union its own terminal with DiffA's: {ts}"
    );
}

/// A cycle member referenced from *outside* the cycle (a struct field) must
/// still resolve to the collapsed alias - the field keeps referencing
/// `DiffB` by name and `DiffB`'s own export is the collapsed union.
#[derive(Type, Serialize)]
#[specta(collect = false)]
struct HoldsDiffB {
    x: DiffB,
}

#[test]
fn cycle_member_referenced_from_outside_the_cycle_stays_a_named_reference() {
    let ts = export::<HoldsDiffB>();
    assert!(ts.contains("x: DiffB"), "field must reference DiffB: {ts}");
    assert!(
        ts.contains("export type DiffB = number | { [key in string]: string };"),
        "DiffB's standalone export must still be collapsed: {ts}"
    );
}

/// Three-cycles collapse the same way as two-cycles: every member unions
/// every terminal reachable in the cycle, its own first.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum Tri1 {
    Next(Box<Tri2>),
    T(String),
}
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum Tri2 {
    Next(Box<Tri3>),
    T(u32),
}
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum Tri3 {
    Next(Box<Tri1>),
    T(bool),
}

#[test]
fn three_cycle_merges_all_terminals_deterministically() {
    let ts = export::<Tri1>();
    assert!(
        ts.contains("export type Tri1 = string | number | boolean;"),
        "{ts}"
    );
    assert!(
        ts.contains("export type Tri2 = number | boolean | string;"),
        "{ts}"
    );
    assert!(
        ts.contains("export type Tri3 = boolean | string | number;"),
        "{ts}"
    );
}

/// A cycle that passes through a *tagged* enum is not alias-transparent:
/// the tag adds wire structure, `ExtBack` renders as an object
/// (`{ V: ThroughExt }`) which defers alias resolution, and the recursion
/// is legal TypeScript. Nothing may be collapsed.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum ThroughExt {
    X(Box<ExtBack>),
    Y(u32),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
enum ExtBack {
    V(Box<ThroughExt>),
}

#[test]
fn cycle_through_externally_tagged_enum_is_not_collapsed() {
    let ts = export::<ThroughExt>();
    assert!(
        ts.contains("export type ThroughExt = ExtBack | number;"),
        "the tagged branch must be kept as a reference: {ts}"
    );
    assert!(
        ts.contains("export type ExtBack = { V: ThroughExt };"),
        "the tagged enum must keep its object shape: {ts}"
    );
}

/// Self-recursive *generic* untagged enums collapse with the parameter kept
/// intact.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum GenRec<T> {
    A(Box<GenRec<T>>),
    B(T),
}

#[test]
fn generic_self_recursive_untagged_enum_collapses_keeping_the_parameter() {
    let ts = export::<GenRec<u32>>();
    assert!(ts.contains("export type GenRec<T> = T;"), "{ts}");
}

/// A generic *mutual* cycle whose members name their parameter differently:
/// merging `GenP`'s `Y(T)` into `GenQ`'s body must rename `T` to `U` (and
/// vice versa), not emit a dangling parameter (`tsc` TS2304).
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum GenP<T> {
    X(Box<GenQ<T>>),
    Y(T),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum GenQ<U> {
    X(Box<GenP<U>>),
    Z(String),
}

#[test]
fn generic_mutual_cycle_renames_parameters_instead_of_dangling() {
    let ts = export::<GenP<u32>>();
    assert!(ts.contains("export type GenP<T> = T | string;"), "{ts}");
    assert!(ts.contains("export type GenQ<U> = string | U;"), "{ts}");
    assert!(
        !ts.contains("= string | T") && !ts.contains("GenQ<U> = T"),
        "GenQ's body must not leak GenP's parameter name: {ts}"
    );
}

/// An untagged enum whose *only* branch is cyclic has no terminal: no finite
/// value of it can ever be serialized, so the precise type is `never`
/// (rather than a panic or an empty union).
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum NoTerminal {
    A(Box<NoTerminal>),
}

#[test]
fn untagged_cycle_without_terminals_collapses_to_never() {
    let ts = export::<NoTerminal>();
    assert!(ts.contains("export type NoTerminal = never;"), "{ts}");
}

/// Variant-level `#[serde(untagged)]` (PR #512) produces the same
/// alias-transparent newtype shape inside an otherwise externally-tagged
/// enum, so the same collapse applies to it.
#[derive(Type, Serialize)]
#[specta(collect = false)]
enum MixedRec {
    V(i32),
    #[serde(untagged)]
    U(Box<MixedRec>),
}

#[test]
fn variant_level_untagged_self_cycle_collapses() {
    let ts = export::<MixedRec>();
    assert!(ts.contains("export type MixedRec = { V: number };"), "{ts}");
}

/// A cycle that hops through a *newtype struct* is still alias-transparent:
/// `NtWrap` exports as the bare alias `type NtWrap = ViaNewtype`, so the
/// naive rendering is a two-alias cycle `tsc` rejects. The enum collapses;
/// the passthrough struct keeps its bare alias body, which is legal once
/// the enum it points at no longer loops.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum ViaNewtype {
    X(Box<NtWrap>),
    Y(u32),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
struct NtWrap(Box<ViaNewtype>);

#[test]
fn cycle_through_newtype_struct_collapses() {
    let ts = export::<ViaNewtype>();
    assert!(ts.contains("export type ViaNewtype = number;"), "{ts}");
    assert!(ts.contains("export type NtWrap = ViaNewtype;"), "{ts}");
}

/// Same through a `#[serde(transparent)]` struct.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum ViaTransparent {
    X(Box<TransWrap>),
    Y(u32),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct TransWrap {
    inner: Box<ViaTransparent>,
}

#[test]
fn cycle_through_serde_transparent_struct_collapses() {
    let ts = export::<ViaTransparent>();
    assert!(ts.contains("export type ViaTransparent = number;"), "{ts}");
    assert!(
        ts.contains("export type TransWrap = ViaTransparent;"),
        "{ts}"
    );
}

/// A recursive branch with an extra *skipped* field is NOT transparent:
/// serde serializes the remaining field as a one-element seq and the
/// exporter renders `[SkipRec]` - a tuple, which TypeScript resolves
/// lazily, so the recursion is legal and the branch must be kept.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum SkipRec {
    A(Box<SkipRec>, #[serde(skip)] String),
    B(u32),
}

#[test]
fn recursive_branch_with_skipped_extra_field_is_kept_as_a_tuple() {
    // serde ground truth: the skipped field leaves a one-element seq.
    let json = serde_json::to_string(&SkipRec::A(Box::new(SkipRec::B(1)), String::new())).unwrap();
    assert_eq!(json, "[1]");

    let ts = export::<SkipRec>();
    assert!(
        ts.contains("export type SkipRec = [SkipRec] | number;"),
        "{ts}"
    );
}

/// A self-reference through `Option` is still an eager alias position
/// (`OptRec | null` is a union member), so it must collapse - but dropping
/// the branch has to keep `null`, because `A(None)` really serializes as
/// `null`.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum OptRec {
    A(Option<Box<OptRec>>),
    B(u32),
}

#[test]
fn cycle_through_option_collapses_but_keeps_null() {
    // serde ground truth: the `None` case is a real `null` wire value.
    assert_eq!(serde_json::to_string(&OptRec::A(None)).unwrap(), "null");

    let ts = export::<OptRec>();
    assert!(ts.contains("export type OptRec = number | null;"), "{ts}");
}

/// Recursive branches that go through deferred structure (`Vec`) are legal
/// TypeScript and must survive the collapse of their transparent siblings.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum ListRec {
    A(Box<ListRec>),
    B(Vec<ListRec>),
    C(u32),
}

#[test]
fn deferred_recursive_branches_survive_the_collapse() {
    let ts = export::<ListRec>();
    assert!(
        ts.contains("export type ListRec = ListRec[] | number;"),
        "{ts}"
    );
}

/// A cycle through a *concrete* generic instantiation
/// (https://github.com/specta-rs/specta/pull/528#discussion_r3584578201):
/// `ConcreteRoot -> GenNode<String> -> ConcreteRoot`. `GenNode`'s `T`
/// positions must merge into `ConcreteRoot` as `string`, and `GenNode<T>`'s
/// own export must union its own `T` branch with everything reachable
/// through `ConcreteRoot` - including its *own* terminals re-instantiated
/// at `T = String`.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum ConcreteRoot {
    A(Box<GenNode<String>>),
    B(u32),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum GenNode<T> {
    A(Box<ConcreteRoot>),
    B(T),
}

#[test]
fn cycle_through_concrete_generic_instantiation_collapses() {
    // serde ground truth: a `ConcreteRoot` value's wire form can be a bare
    // string (through `GenNode<String>::B`), and a `GenNode<T>` value's wire
    // form can be a bare number (through `ConcreteRoot::B`).
    let json =
        serde_json::to_string(&ConcreteRoot::A(Box::new(GenNode::B("x".to_string())))).unwrap();
    assert_eq!(json, "\"x\"");
    let json = serde_json::to_string(&GenNode::<bool>::A(Box::new(ConcreteRoot::B(42)))).unwrap();
    assert_eq!(json, "42");

    let ts = export::<ConcreteRoot>();
    assert!(
        ts.contains("export type ConcreteRoot = number | string;"),
        "ConcreteRoot must union its own terminal with GenNode<String>'s: {ts}"
    );
    assert!(
        ts.contains("export type GenNode<T> = T | number | string;"),
        "GenNode<T> must union its own branch with the cycle's terminals: {ts}"
    );
    assert!(
        !ts.contains("= GenNode") && !ts.contains("= ConcreteRoot"),
        "no alias in the cycle may reference another member: {ts}"
    );
}

use specta_typescript::branded;
branded!(
    #[derive(Serialize)]
    pub struct BrandId<T>(T) as "BrandId"
);

/// A generic cycle whose terminal branch wraps the parameter in a *branded*
/// opaque payload
/// (https://github.com/specta-rs/specta/pull/528#discussion_r3584578203):
/// merging `BrandP<T>::Y(BrandId<T>)` into `BrandQ<U>`'s body must rewrite
/// the `T` *inside* the branded payload to `U`, not leak a dangling `T`.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum BrandP<T> {
    X(Box<BrandQ<T>>),
    Y(BrandId<T>),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum BrandQ<U> {
    X(Box<BrandP<U>>),
    Z(String),
}

#[test]
fn generic_cycle_with_branded_payload_rewrites_the_payload_parameter() {
    // serde ground truth: a `BrandQ<bool>` value's wire form can be a bare
    // boolean, through `BrandP<bool>::Y(BrandId(true))`.
    let json =
        serde_json::to_string(&BrandQ::<bool>::X(Box::new(BrandP::Y(BrandId(true))))).unwrap();
    assert_eq!(json, "true");

    let ts = export::<BrandP<bool>>();
    assert!(
        ts.contains("export type BrandP<T> = T & { readonly __brand: \"BrandId\" } | string;")
            || ts.contains(
                "export type BrandP<T> = (T & { readonly __brand: \"BrandId\" }) | string;"
            ),
        "BrandP must keep its own branded branch in terms of T: {ts}"
    );
    assert!(
        ts.contains("U & { readonly __brand: \"BrandId\" }"),
        "BrandQ's merged branded branch must use U, not T: {ts}"
    );
    let brand_q_line = ts
        .lines()
        .find(|line| line.starts_with("export type BrandQ"))
        .expect("BrandQ must be exported");
    assert!(
        !brand_q_line.contains('T'),
        "BrandQ's body must not leak BrandP's parameter name: {brand_q_line}"
    );
}

/// An opaque reference the exporter cannot see into (only this crate's
/// `Branded`/`define` payloads can be inspected), sitting in a generic
/// cycle member whose parameters must be rewritten. The payload *might*
/// mention the member's parameter, so the collapse cannot prove the merge
/// sound - and falling back to the naive rendering would emit the illegal
/// TS2456 alias cycle. The export must fail with an honest error instead.
struct CustomOpaque;

#[derive(PartialEq, Eq, Hash)]
struct CustomOpaqueState;

impl Type for CustomOpaque {
    fn definition(_: &mut Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Reference(specta::datatype::Reference::opaque(
            CustomOpaqueState,
        ))
    }
}

impl Serialize for CustomOpaque {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_unit()
    }
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum OpaqueP<T> {
    X(Box<OpaqueQ<T>>),
    Y(T),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum OpaqueQ<U> {
    X(Box<OpaqueP<U>>),
    Z(CustomOpaque),
}

#[test]
fn generic_cycle_with_uninspectable_opaque_payload_fails_honestly() {
    let err = Typescript::default()
        .export(
            &Types::default().register::<OpaqueP<u32>>(),
            specta_serde::Format,
        )
        .expect_err("collapse cannot prove the opaque payload safe, so the export must error");

    let message = err.to_string();
    assert!(
        message.contains("recursive type-alias cycle") && message.contains("opaque"),
        "error should explain the unrepresentable cycle: {message}"
    );
}

/// A pass-through [`specta::Format`] for the dynamically-built fixtures
/// below: they model the post-serde untagged shape directly (bare newtype
/// variants), so no serde rewriting must run over them.
struct RawFormat;

impl specta::Format for RawFormat {
    fn map_types(&self, types: &Types) -> Result<std::borrow::Cow<'_, Types>, specta::FormatError> {
        Ok(std::borrow::Cow::Owned(types.clone()))
    }

    fn map_type(
        &self,
        _types: &Types,
        dt: &specta::datatype::DataType,
    ) -> Result<std::borrow::Cow<'_, specta::datatype::DataType>, specta::FormatError> {
        Ok(std::borrow::Cow::Owned(dt.clone()))
    }
}

/// Builds `enum <name><T> { V0(<name><arg(0)>), ..., Terminal(T) }` as a
/// dynamically-constructed [`Types`] graph, with each self-edge's `T`
/// instantiated at `arg(k)`. Static `#[derive]`d types can't express the
/// shapes these tests need (huge or growing instantiation sets), so this
/// models the untagged wire shape - bare newtype variants - directly.
fn dynamic_self_cycle(
    name: &'static str,
    edges: usize,
    arg: impl Fn(usize) -> specta::datatype::DataType,
) -> Types {
    use specta::datatype::{
        DataType, Enum, Field, Generic, GenericDefinition, NamedDataType, Variant,
    };

    let mut types = Types::default();
    {
        let mut ndt = NamedDataType::new(name);
        let self_ref = types.declare(ndt.clone());
        let t = GenericDefinition::new("T".into(), None);
        ndt.generics = std::borrow::Cow::Owned(vec![t.clone()]);

        let mut e = Enum::default();
        for k in 0..edges {
            let reference = self_ref.reference(vec![(t.reference(), arg(k))]);
            e.variants.push((
                format!("V{k}").into(),
                Variant::unnamed()
                    .field(Field::new(DataType::Reference(reference)))
                    .build(),
            ));
        }
        e.variants.push((
            "Terminal".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Generic(Generic::new("T".into()))))
                .build(),
        ));
        ndt.ty = Some(DataType::Enum(e));
        *types.get_mut(&self_ref).expect("declared above") = ndt;
        self_ref
    };
    types
}

/// A cycle whose instantiation set is large but *finite*
/// (https://github.com/specta-rs/specta/pull/528#discussion_r3584652533):
/// `Many<T>` has 70 self-edges, each at a distinct concrete argument. The
/// substitution walk must run to its fixed point and collapse - a step
/// budget sized at 64 used to give up first and fail the export even
/// though the substitutions converge.
#[test]
fn large_finite_instantiation_set_reaches_its_fixed_point() {
    use specta::datatype::{DataType, Primitive};

    let types = dynamic_self_cycle("Many", 70, |k| {
        // 70 structurally-distinct concrete arguments: k-times-nullable u8.
        let mut dt = DataType::Primitive(Primitive::u8);
        for _ in 0..k {
            dt = DataType::Nullable(Box::new(dt));
        }
        dt
    });

    let ts = Typescript::default()
        .export(&types, RawFormat)
        .expect("a finite instantiation set must converge and collapse");
    assert!(
        ts.contains("export type Many<T> = T | number"),
        "Many must collapse to its terminal branch under every instantiation: {ts}"
    );
    assert!(
        !ts.contains("Many<") || !ts[ts.find('=').unwrap()..].contains("Many<"),
        "no self-reference may survive the collapse: {ts}"
    );
}

/// The genuinely divergent control: `Diverge<T>`'s self-edge instantiates
/// `T` at `T | null`, so every trip around the cycle grows the argument
/// and the instantiation set never converges. Only dynamically-built
/// [`Types`] can express this (serde would need infinite monomorphization);
/// the export must fail with an honest error rather than hang or emit the
/// illegal TS2456 alias.
#[test]
fn divergent_instantiation_set_still_fails_honestly() {
    use specta::datatype::{DataType, Generic};

    let types = dynamic_self_cycle("Diverge", 1, |_| {
        DataType::Nullable(Box::new(DataType::Generic(Generic::new("T".into()))))
    });

    let err = with_timeout(Duration::from_secs(20), move || {
        Typescript::default().export(&types, RawFormat)
    })
    .expect_err("a divergent instantiation set must fail the export");

    let message = err.to_string();
    assert!(
        message.contains("recursive type-alias cycle") && message.contains("converge"),
        "error should explain the divergence: {message}"
    );
}

/// Builds the two-node cycle `DefP<T> -> DefQ<U> -> DefP<T>` where `DefQ`'s
/// terminal branch is `define(<raw>)` - raw TypeScript text the exporter
/// cannot rewrite. `DefQ` is reached with the non-identity substitution
/// `U -> T`, so merging its terminal into `DefP`'s body is only sound if
/// the raw text doesn't mention `U`.
fn define_cycle(raw: &'static str) -> Types {
    use specta::datatype::{DataType, Enum, Field, GenericDefinition, NamedDataType, Variant};

    let mut types = Types::default();
    {
        let mut p = NamedDataType::new("DefP");
        let p_ref = types.declare(p.clone());
        let t = GenericDefinition::new("T".into(), None);
        p.generics = std::borrow::Cow::Owned(vec![t.clone()]);

        let u = GenericDefinition::new("U".into(), None);
        let q = {
            let mut q = NamedDataType::new("DefQ");
            q.generics = std::borrow::Cow::Owned(vec![u.clone()]);
            let mut e = Enum::default();
            e.variants.push((
                "X".into(),
                Variant::unnamed()
                    .field(Field::new(DataType::Reference(p_ref.reference(vec![(
                        t.reference(),
                        DataType::Generic(u.reference()),
                    )]))))
                    .build(),
            ));
            e.variants.push((
                "Z".into(),
                Variant::unnamed()
                    .field(Field::new(DataType::Reference(specta_typescript::define(
                        raw,
                    ))))
                    .build(),
            ));
            q.ty = Some(DataType::Enum(e));
            types.declare(q)
        };

        let mut e = Enum::default();
        e.variants.push((
            "X".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Reference(q.reference(vec![(
                    u.reference(),
                    DataType::Generic(t.reference()),
                )]))))
                .build(),
        ));
        e.variants.push((
            "Y".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Generic(t.reference())))
                .build(),
        ));
        p.ty = Some(DataType::Enum(e));
        *types.get_mut(&p_ref).expect("declared above") = p;
        p_ref
    };
    types
}

/// A cycle member's terminal branch is raw TypeScript that *names the
/// member's generic parameter*
/// (https://github.com/specta-rs/specta/pull/528#discussion_r3584719985):
/// `define("ReadonlyArray<U>")` merged into `DefP<T>`'s body under the
/// substitution `U -> T` would leave the raw `U` untouched - a dangling
/// parameter. Raw text can't be rewritten, so the export must fail with
/// the honest unrepresentable-cycle error instead.
#[test]
fn define_mentioning_a_renamed_parameter_fails_honestly() {
    let err = Typescript::default()
        .export(&define_cycle("ReadonlyArray<U>"), RawFormat)
        .expect_err("raw TypeScript naming a rewritten parameter cannot be merged");

    let message = err.to_string();
    assert!(
        message.contains("recursive type-alias cycle") && message.contains('U'),
        "error should explain which parameter the raw text mentions: {message}"
    );
}

/// The narrow allowance: raw text that does not mention any rewritten
/// parameter as a standalone identifier is unaffected by the substitution
/// and may be merged. `"Unit"` contains the letter `U` but not the
/// *identifier* `U`, so the word-boundary scan must let it through.
#[test]
fn define_not_mentioning_any_renamed_parameter_still_collapses() {
    let ts = Typescript::default()
        .export(&define_cycle("Unit"), RawFormat)
        .expect("raw TypeScript that mentions no rewritten parameter is safe to merge");

    assert!(
        ts.contains("export type DefP<T> = T | Unit;"),
        "DefP must merge DefQ's raw terminal branch verbatim: {ts}"
    );
}

/// Control: `define(...)` under an *identity* substitution (a non-generic
/// cycle) keeps working exactly as before, whatever the raw text says -
/// nothing is being rewritten, so the raw text can't be invalidated.
#[test]
fn define_in_a_non_generic_cycle_is_untouched() {
    use specta::datatype::{DataType, Enum, Field, NamedDataType, Variant};

    let mut types = Types::default();
    {
        let mut ndt = NamedDataType::new("DefSelf");
        let self_ref = types.declare(ndt.clone());
        let mut e = Enum::default();
        e.variants.push((
            "X".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Reference(self_ref.reference(vec![]))))
                .build(),
        ));
        e.variants.push((
            "Z".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Reference(specta_typescript::define(
                    "`${string}-id`",
                ))))
                .build(),
        ));
        ndt.ty = Some(DataType::Enum(e));
        *types.get_mut(&self_ref).expect("declared above") = ndt;
        self_ref
    };

    let ts = Typescript::default()
        .export(&types, RawFormat)
        .expect("identity substitutions never invalidate raw TypeScript");
    assert!(
        ts.contains("export type DefSelf = `${string}-id`;"),
        "the raw terminal must survive the collapse verbatim: {ts}"
    );
}

/// Builds the cycle `OmitRoot -> OmitNode<T> -> OmitRoot` where *both*
/// edges pass no explicit generic arguments, and `OmitNode`'s `T` has the
/// given declared default. Normal reference rendering fills omitted
/// parameters (declared default, then `unknown`); the collapse must
/// resolve the edge's substitution identically.
fn omitted_args_cycle(default: Option<specta::datatype::DataType>) -> Types {
    use specta::datatype::{DataType, Enum, Field, GenericDefinition, NamedDataType, Variant};

    let mut types = Types::default();
    {
        let mut root = NamedDataType::new("OmitRoot");
        let root_ref = types.declare(root.clone());
        let node = {
            let mut node = NamedDataType::new("OmitNode");
            let t = GenericDefinition::new("T".into(), default);
            node.generics = std::borrow::Cow::Owned(vec![t.clone()]);
            let mut e = Enum::default();
            e.variants.push((
                "X".into(),
                Variant::unnamed()
                    .field(Field::new(DataType::Reference(root_ref.reference(vec![]))))
                    .build(),
            ));
            e.variants.push((
                "Term".into(),
                Variant::unnamed()
                    .field(Field::new(DataType::Generic(t.reference())))
                    .build(),
            ));
            node.ty = Some(DataType::Enum(e));
            types.declare(node)
        };

        let mut e = Enum::default();
        e.variants.push((
            "X".into(),
            // No explicit generic arguments: rendering would fill the
            // declared default / `unknown` here.
            Variant::unnamed()
                .field(Field::new(DataType::Reference(node.reference(vec![]))))
                .build(),
        ));
        e.variants.push((
            "Y".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Primitive(
                    specta::datatype::Primitive::u32,
                )))
                .build(),
        ));
        root.ty = Some(DataType::Enum(e));
        *types.get_mut(&root_ref).expect("declared above") = root;
        root_ref
    };
    types
}

/// A cycle edge that *omits* its generic arguments
/// (https://github.com/specta-rs/specta/pull/528#discussion_r3584769995):
/// `OmitNode<T = string>`'s `T` must be filled with the declared default -
/// exactly as `resolved_reference_generics` does for ordinary reference
/// rendering - not reported as "no instantiation".
#[test]
fn omitted_generic_arguments_fall_back_to_the_declared_default() {
    use specta::datatype::{DataType, Primitive};

    let types = omitted_args_cycle(Some(DataType::Primitive(Primitive::str)));

    let ts = Typescript::default()
        .export(&types, RawFormat)
        .expect("omitted arguments must resolve to the declared default");
    assert!(
        ts.contains("export type OmitRoot = number | string;"),
        "OmitRoot must merge OmitNode's terminal at the default `string`: {ts}"
    );
    assert!(
        ts.contains("OmitNode<T = string> = T | number | string;"),
        "OmitNode must union its own branch, the cycle's terminals, and its defaulted instantiation: {ts}"
    );
}

/// Without a declared default, normal rendering fills an omitted parameter
/// with `unknown`; the collapse must produce the same instantiation.
#[test]
fn omitted_generic_arguments_without_a_default_fall_back_to_unknown() {
    let types = omitted_args_cycle(None);

    let ts = Typescript::default()
        .export(&types, RawFormat)
        .expect("omitted arguments without a default must resolve to `unknown`");
    assert!(
        ts.contains("export type OmitRoot = number | unknown;"),
        "OmitRoot must merge OmitNode's terminal at `unknown`: {ts}"
    );
}

/// Builds the cycle `RevRoot -> RevGen<arg> -> RevRoot` where `RevGen<T>`
/// has the terminal branch `B(T)` - so the *substituted* form of `B(T)`
/// can itself point back into the cycle, which only a post-substitution
/// back-edge check can see.
fn revealed_backedge_cycle(
    arg: impl FnOnce(
        &specta::datatype::NamedReference,
        &specta::datatype::NamedReference,
        &specta::datatype::GenericDefinition,
    ) -> specta::datatype::DataType,
) -> Types {
    use specta::datatype::{DataType, Enum, Field, GenericDefinition, NamedDataType, Variant};

    let mut types = Types::default();
    {
        let mut root = NamedDataType::new("RevRoot");
        let root_ref = types.declare(root.clone());
        let t = GenericDefinition::new("T".into(), None);
        let node = {
            let mut node = NamedDataType::new("RevGen");
            node.generics = std::borrow::Cow::Owned(vec![t.clone()]);
            let mut e = Enum::default();
            e.variants.push((
                "X".into(),
                Variant::unnamed()
                    .field(Field::new(DataType::Reference(root_ref.reference(vec![]))))
                    .build(),
            ));
            e.variants.push((
                "B".into(),
                Variant::unnamed()
                    .field(Field::new(DataType::Generic(t.reference())))
                    .build(),
            ));
            node.ty = Some(DataType::Enum(e));
            types.declare(node)
        };

        let instantiation = arg(&root_ref, &node, &t);
        let mut e = Enum::default();
        e.variants.push((
            "X".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Reference(
                    node.reference(vec![(t.reference(), instantiation)]),
                )))
                .build(),
        ));
        e.variants.push((
            "Y".into(),
            Variant::unnamed()
                .field(Field::new(DataType::Primitive(
                    specta::datatype::Primitive::u32,
                )))
                .build(),
        ));
        root.ty = Some(DataType::Enum(e));
        *types.get_mut(&root_ref).expect("declared above") = root;
        root_ref
    };
    types
}

/// `RevRoot -> RevGen<RevRoot> -> RevRoot`
/// (https://github.com/specta-rs/specta/pull/528#discussion_r3584833518):
/// `RevGen`'s terminal `B(T)` substitutes to a bare `RevRoot` reference -
/// a back edge only visible *after* substitution. Wire semantics:
/// `RevGen::<RevRoot>::B(root_value)` serializes as the inner `RevRoot`
/// value, so the branch is a self-reference contributing nothing; the old
/// pre-substitution check kept it and emitted `RevRoot = number | RevRoot`
/// (TS2456).
#[test]
fn substitution_revealed_back_edge_is_dropped() {
    use specta::datatype::DataType;

    let ts = Typescript::default()
        .export(
            &revealed_backedge_cycle(|root, _, _| DataType::Reference(root.reference(vec![]))),
            RawFormat,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("export type RevRoot = number;"),
        "the T = RevRoot branch is a self-reference and must be dropped: {ts}"
    );
    assert!(
        ts.contains("export type RevGen<T> = T | number;"),
        "RevGen must keep its own parameter branch and the cycle's terminal: {ts}"
    );
}

/// Same, but `T` maps to a *concrete instantiation* of a cycle member:
/// `RevRoot -> RevGen<RevGen<string>>`. The substituted `B(T)` branch is a
/// back edge into `RevGen` at the new instantiation `T = string`, whose
/// terminals must be merged (a value can bottom out at
/// `RevGen::<String>::B("s")`, i.e. a bare string on the wire) - not
/// dropped outright and not kept as an illegal alias.
#[test]
fn substitution_revealed_back_edge_propagates_its_instantiation() {
    use specta::datatype::{DataType, Primitive};

    let ts = Typescript::default()
        .export(
            &revealed_backedge_cycle(|_, node, t| {
                DataType::Reference(
                    node.reference(vec![(t.reference(), DataType::Primitive(Primitive::str))]),
                )
            }),
            RawFormat,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("export type RevRoot = number | string;"),
        "RevGen<string>'s terminal must merge into RevRoot: {ts}"
    );
    assert!(
        ts.contains("export type RevGen<T> = T | number | string;"),
        "RevGen must merge every instantiation reachable in the cycle: {ts}"
    );
}

/// A generic passthrough: `PassGen<T>`'s only branch is the bare parameter,
/// so `type PassGen<T> = T` and any eager use of `PassGen<X>` resolves
/// straight to `X`.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum PassGen<T> {
    B(T),
}

/// A cycle hidden entirely behind a generic argument
/// (https://github.com/specta-rs/specta/pull/528#discussion_r3584908691):
/// `PassRoot -> PassGen<PassRoot>` where `PassGen` itself has *no*
/// reference back - the edge to `PassRoot` is carried by the argument.
/// Static discovery saw no cycle and emitted
/// `PassRoot = PassGen<PassRoot> | number; PassGen<T> = T;`, which `tsc`
/// rejects with TS2456.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum PassRoot {
    X(PassGen<Box<PassRoot>>),
    Y(u32),
}

#[test]
fn cycle_hidden_behind_a_generic_passthrough_collapses() {
    // serde ground truth: the passthrough branch serializes as the inner
    // `PassRoot` value - a pure self-reference contributing nothing.
    let json = serde_json::to_string(&PassRoot::X(PassGen::B(Box::new(PassRoot::Y(42))))).unwrap();
    assert_eq!(json, "42");

    let ts = export::<PassRoot>();
    assert!(
        ts.contains("export type PassRoot = number;"),
        "the argument-carried self-reference must be dropped: {ts}"
    );
    assert!(
        ts.contains("export type PassGen<T> = T;"),
        "PassGen's standalone export is legal TypeScript and must stay as-is: {ts}"
    );
}

/// Two levels of passthrough: `PassGen2<T> = PassGen<T>` and
/// `PassGen<T> = T`, so `PassRoot2 -> PassGen2<PassRoot2>` resolves back to
/// `PassRoot2` through both.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum PassGen2<T> {
    B(PassGen<T>),
}

#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum PassRoot2 {
    X(PassGen2<Box<PassRoot2>>),
    Y(u32),
}

#[test]
fn cycle_hidden_behind_two_generic_passthroughs_collapses() {
    let json = serde_json::to_string(&PassRoot2::X(PassGen2::B(PassGen::B(Box::new(
        PassRoot2::Y(7),
    )))))
    .unwrap();
    assert_eq!(json, "7");

    let ts = export::<PassRoot2>();
    assert!(
        ts.contains("export type PassRoot2 = number;"),
        "the two-level argument-carried self-reference must be dropped: {ts}"
    );
    assert!(
        ts.contains("export type PassGen2<T> = PassGen<T>;"),
        "PassGen2's standalone export is legal and must stay as-is: {ts}"
    );
}

/// Control: a passthrough whose argument is *not* cyclic creates no edge
/// back and therefore no false SCC - the reference renders exactly as
/// before.
#[derive(Type, Serialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum PassRootStr {
    X(PassGen<String>),
    Y(u32),
}

#[test]
fn generic_passthrough_with_non_cyclic_argument_is_unaffected() {
    let ts = export::<PassRootStr>();
    assert!(
        ts.contains("export type PassRootStr = PassGen<string> | number;"),
        "no cycle exists, so nothing may be collapsed: {ts}"
    );
}
