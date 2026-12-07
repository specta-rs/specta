//! Regression tests for container-level `#[serde(rename = "...")]` on enums.
//!
//! `#[serde(rename = "...")]` on a struct renames the exported type, but the
//! same attribute on an enum was silently ignored (the underlying rewrite only
//! ever inspected `DataType::Struct`). These tests pin down that enums and
//! structs behave identically for container renames: plain `rename`,
//! two-sided `rename(serialize = ..., deserialize = ...)`, one-sided/differing
//! renames (which require `PhasesFormat`), symmetric renames on types that
//! split for unrelated reasons, references to renamed enums, generics, and
//! name collisions.

use serde::{Deserialize, Serialize};
use specta::{Type, Types};
use specta_typescript::Typescript;

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "RenamedStructX")]
struct StructRename {
    a: i32,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "RenamedEnumX")]
enum EnumRename {
    A,
}

/// Control test pinning the (already correct) struct behaviour, so the enum
/// tests below can be read as demonstrating parity with it.
#[test]
fn struct_container_rename_is_honored() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<StructRename>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("export type RenamedStructX = "),
        "expected struct container rename to be honored, got:\n{ts}"
    );
    assert!(
        !ts.contains("StructRename"),
        "the original (un-renamed) struct name should not appear, got:\n{ts}"
    );
}

/// This is the bug: the enum equivalent of `struct_container_rename_is_honored`
/// was silently ignoring the container rename.
#[test]
fn enum_container_rename_is_honored() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<EnumRename>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("export type RenamedEnumX = "),
        "expected enum container rename to be honored, got:\n{ts}"
    );
    assert!(
        !ts.contains("EnumRename"),
        "the original (un-renamed) enum name should not appear, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(serialize = "TwoSidedEnumRename", deserialize = "TwoSidedEnumRename"))]
enum EnumTwoSidedRename {
    A,
    B,
}

/// `rename(serialize = X, deserialize = X)` with equal values on both sides
/// must behave the same as a plain `rename = X` under the unified `Format`.
#[test]
fn enum_two_sided_equal_rename_is_honored_under_format() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<EnumTwoSidedRename>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("export type TwoSidedEnumRename = "),
        "expected two-sided (equal) enum container rename to be honored, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(tag = "kind")]
#[serde(rename(
    serialize = "StructPhaseSpecificRenameSerializeControl",
    deserialize = "StructPhaseSpecificRenameDeserializeControl"
))]
struct StructPhaseSpecificRenameControl {
    a: String,
}

/// Control test: a struct with a one-sided/differing container rename
/// requires `PhasesFormat` and splits into `*_Serialize` / `*_Deserialize`
/// named types using the *renamed* base name.
#[test]
fn struct_phase_specific_rename_splits_under_phases_format() {
    let err = Typescript::default()
        .export(
            &Types::default().register::<StructPhaseSpecificRenameControl>(),
            specta_serde::Format,
        )
        .expect_err("differing phase renames should require PhasesFormat");
    assert!(err.to_string().contains("StructPhaseSpecificRename"));

    let ts = Typescript::default()
        .export(
            &Types::default().register::<StructPhaseSpecificRenameControl>(),
            specta_serde::PhasesFormat,
        )
        .expect("export should succeed");

    // Differing phase renames are used verbatim (no `_Serialize`/`_Deserialize`
    // suffix): the user already authored a distinct name per phase.
    assert!(
        ts.contains("export type StructPhaseSpecificRenameSerializeControl = "),
        "expected serialize-phase renamed name, got:\n{ts}"
    );
    assert!(
        ts.contains("export type StructPhaseSpecificRenameDeserializeControl = "),
        "expected deserialize-phase renamed name, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(
    serialize = "EnumPhaseSpecificRenameSerialize",
    deserialize = "EnumPhaseSpecificRenameDeserialize"
))]
enum EnumPhaseSpecificRename {
    A,
    B(String),
}

/// The enum equivalent of `struct_phase_specific_rename_splits_under_phases_format`:
/// a one-sided/differing container rename on an enum should require
/// `PhasesFormat` and split using the renamed base name, exactly like a struct.
#[test]
fn enum_phase_specific_rename_splits_under_phases_format() {
    let err = Typescript::default()
        .export(
            &Types::default().register::<EnumPhaseSpecificRename>(),
            specta_serde::Format,
        )
        .expect_err("differing phase renames should require PhasesFormat");
    assert!(err.to_string().contains("EnumPhaseSpecificRename"));

    let ts = Typescript::default()
        .export(
            &Types::default().register::<EnumPhaseSpecificRename>(),
            specta_serde::PhasesFormat,
        )
        .expect("export should succeed");

    // Exactly like structs, differing phase renames are used verbatim (no
    // `_Serialize`/`_Deserialize` suffix).
    assert!(
        ts.contains("export type EnumPhaseSpecificRenameSerialize = "),
        "expected serialize-phase renamed name, got:\n{ts}"
    );
    assert!(
        ts.contains("export type EnumPhaseSpecificRenameDeserialize = "),
        "expected deserialize-phase renamed name, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(serialize = "EnumOneSidedRenameWire"))]
enum EnumOneSidedRename {
    A,
    B(String),
}

/// A *one-sided* container rename on an enum must be rejected under the
/// unified `Format`, exactly like structs: the exported name would only match
/// one direction of the wire format. Under `PhasesFormat` it splits, using the
/// serialize rename verbatim and the suffixed original name for deserialize.
///
/// The unified-mode rejection is #518's centralized asymmetry validation
/// (<https://github.com/specta-rs/specta/pull/518>), which covers both
/// structs and enums. Raised in
/// <https://github.com/specta-rs/specta/pull/525#discussion_r3584444653>.
#[test]
fn enum_one_sided_rename_requires_phases_format() {
    let err = Typescript::default()
        .export(
            &Types::default().register::<EnumOneSidedRename>(),
            specta_serde::Format,
        )
        .expect_err("one-sided enum container rename must be rejected under Format");
    assert!(err.to_string().contains("EnumOneSidedRename"));

    let ts = Typescript::default()
        .export(
            &Types::default().register::<EnumOneSidedRename>(),
            specta_serde::PhasesFormat,
        )
        .expect("export should succeed");
    assert!(
        ts.contains("export type EnumOneSidedRenameWire = ")
            && ts.contains("export type EnumOneSidedRename_Deserialize = "),
        "expected per-phase names for one-sided enum rename, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(serialize = "StructRenameNoop"))]
struct StructRenameNoop {
    a: String,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(serialize = "EnumRenameNoop"))]
enum EnumRenameNoop {
    A,
    B(String),
}

/// A one-sided container rename whose value equals the type's own name is an
/// effective no-op: validation already compares *effective* names (defaulting
/// the missing side to the type's name), so the unified `Format` accepts it.
/// `PhasesFormat` must treat it the same way — symmetric — and produce the
/// standard `_Serialize`/`_Deserialize` suffixed names instead of taking the
/// authored-distinct-names path, which would collide with the phased wrapper
/// type that keeps the original name.
/// <https://github.com/specta-rs/specta/pull/525#discussion_r3584794131>
#[test]
fn noop_one_sided_rename_is_treated_as_symmetric() {
    for (name, unified, phased) in [
        (
            "struct",
            Typescript::default().export(
                &Types::default().register::<StructRenameNoop>(),
                specta_serde::Format,
            ),
            Typescript::default().export(
                &Types::default().register::<StructRenameNoop>(),
                specta_serde::PhasesFormat,
            ),
        ),
        (
            "enum",
            Typescript::default().export(
                &Types::default().register::<EnumRenameNoop>(),
                specta_serde::Format,
            ),
            Typescript::default().export(
                &Types::default().register::<EnumRenameNoop>(),
                specta_serde::PhasesFormat,
            ),
        ),
    ] {
        let unified = unified
            .unwrap_or_else(|err| panic!("no-op {name} rename should export under Format: {err}"));
        assert!(
            unified.contains(&format!(
                "export type {}RenameNoop = ",
                if name == "struct" { "Struct" } else { "Enum" }
            )),
            "expected unified export under the original name, got:\n{unified}"
        );

        let phased = phased.unwrap_or_else(|err| {
            panic!("no-op {name} rename should export under PhasesFormat: {err}")
        });
        let prefix = if name == "struct" { "Struct" } else { "Enum" };
        assert!(
            phased.contains(&format!("export type {prefix}RenameNoop_Serialize = "))
                && phased.contains(&format!("export type {prefix}RenameNoop_Deserialize = ")),
            "expected suffixed phase names for no-op {name} rename, got:\n{phased}"
        );
    }
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(serialize = "StructSuffixClash_Deserialize"))]
struct StructSuffixClash {
    a: String,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(serialize = "EnumSuffixClash_Deserialize"))]
enum EnumSuffixClash {
    A,
    B(String),
}

/// Adversarial case: an authored one-sided rename that equals the fallback
/// name generated for the *other* phase (`rename(serialize =
/// "Foo_Deserialize")` on `Foo`). The authored name is the user's explicit
/// wire/export name, so it is honored verbatim; the generated sibling name is
/// ours to pick, so it is disambiguated by appending its phase suffix again
/// (`Foo_Deserialize_Deserialize`) instead of colliding.
/// <https://github.com/specta-rs/specta/pull/525#discussion_r3584832948>
#[test]
fn authored_rename_clashing_with_generated_suffix_is_disambiguated() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<StructSuffixClash>(),
            specta_serde::PhasesFormat,
        )
        .expect("struct export should succeed");
    assert!(
        ts.contains("export type StructSuffixClash_Deserialize = ")
            && ts.contains("export type StructSuffixClash_Deserialize_Deserialize = "),
        "expected authored serialize name plus disambiguated deserialize name, got:\n{ts}"
    );

    let ts = Typescript::default()
        .export(
            &Types::default().register::<EnumSuffixClash>(),
            specta_serde::PhasesFormat,
        )
        .expect("enum export should succeed");
    assert!(
        ts.contains("export type EnumSuffixClash_Deserialize = ")
            && ts.contains("export type EnumSuffixClash_Deserialize_Deserialize = "),
        "expected authored serialize name plus disambiguated deserialize name, got:\n{ts}"
    );
    assert!(
        ts.contains("export type EnumSuffixClash = EnumSuffixClash_Deserialize | EnumSuffixClash_Deserialize_Deserialize;"),
        "expected the phased wrapper to reference both disambiguated phases, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "RenamedSymmetricSplitStruct")]
struct SymmetricRenameSplitStruct {
    a: String,
    #[serde(skip_serializing)]
    b: i32,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(untagged, rename = "RenamedSymmetricSplitUntagged")]
enum SymmetricRenameSplitUntaggedEnum {
    A(String),
    #[serde(skip_serializing)]
    B(i32),
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "RenamedSymmetricSplitTagged")]
enum SymmetricRenameSplitTaggedEnum {
    A,
    #[serde(skip_serializing)]
    B(String),
}

/// The phased *wrapper* type must also honor a symmetric container rename:
/// the public name of a split type is the wrapper, and leaving it as the Rust
/// name would mean `PhasesFormat` still ignores the rename in the split case.
/// (Authored-distinct per-phase renames intentionally keep the Rust name for
/// the wrapper: there is no single user-authored name to give it.)
/// <https://github.com/specta-rs/specta/pull/525#discussion_r3584890853>
#[test]
fn symmetric_rename_applies_to_split_wrapper() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<SymmetricRenameSplitStruct>(),
            specta_serde::PhasesFormat,
        )
        .expect("struct export should succeed");
    assert!(
        ts.contains(
            "export type RenamedSymmetricSplitStruct = RenamedSymmetricSplitStruct_Serialize | RenamedSymmetricSplitStruct_Deserialize;"
        ),
        "expected the struct wrapper to use the symmetric rename, got:\n{ts}"
    );
    assert!(
        !ts.contains("SymmetricRenameSplitStruct ="),
        "the original (un-renamed) struct name should not be exported, got:\n{ts}"
    );

    let ts = Typescript::default()
        .export(
            &Types::default().register::<SymmetricRenameSplitTaggedEnum>(),
            specta_serde::PhasesFormat,
        )
        .expect("enum export should succeed");
    assert!(
        ts.contains(
            "export type RenamedSymmetricSplitTagged = RenamedSymmetricSplitTagged_Serialize | RenamedSymmetricSplitTagged_Deserialize;"
        ),
        "expected the enum wrapper to use the symmetric rename, got:\n{ts}"
    );
    assert!(
        !ts.contains("SymmetricRenameSplitTaggedEnum ="),
        "the original (un-renamed) enum name should not be exported, got:\n{ts}"
    );
}

/// A symmetric container rename on a type that splits for an unrelated reason
/// (here a directional skip) must keep the phase suffix on the *renamed* base
/// name; the rename alone can't distinguish the two phases.
#[test]
fn symmetric_rename_on_split_types_keeps_phase_suffix() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<SymmetricRenameSplitStruct>(),
            specta_serde::PhasesFormat,
        )
        .expect("struct export should succeed");
    assert!(
        ts.contains("export type RenamedSymmetricSplitStruct_Serialize = ")
            && ts.contains("export type RenamedSymmetricSplitStruct_Deserialize = "),
        "expected suffixed renamed struct names, got:\n{ts}"
    );

    let ts = Typescript::default()
        .export(
            &Types::default().register::<SymmetricRenameSplitUntaggedEnum>(),
            specta_serde::PhasesFormat,
        )
        .expect("untagged enum export should succeed");
    assert!(
        ts.contains("export type RenamedSymmetricSplitUntagged_Serialize = ")
            && ts.contains("export type RenamedSymmetricSplitUntagged_Deserialize = "),
        "expected suffixed renamed untagged enum names, got:\n{ts}"
    );

    let ts = Typescript::default()
        .export(
            &Types::default().register::<SymmetricRenameSplitTaggedEnum>(),
            specta_serde::PhasesFormat,
        )
        .expect("tagged enum export should succeed");
    assert!(
        ts.contains("export type RenamedSymmetricSplitTagged_Serialize = ")
            && ts.contains("export type RenamedSymmetricSplitTagged_Deserialize = "),
        "expected suffixed renamed tagged enum names, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenedInner {
    x: i32,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "RenamedFlattenedStruct")]
struct FlattenedStructRename {
    a: String,
    #[serde(flatten)]
    inner: FlattenedInner,
}

/// The container rename must be read from the pre-rewrite attributes: lowering
/// a flattened struct replaces the `DataType::Struct` with an `Intersection`,
/// which used to silently drop the rename when it was computed afterwards.
#[test]
fn struct_container_rename_survives_flatten_lowering() {
    let ts = Typescript::default()
        .export(
            &Types::default()
                .register::<FlattenedInner>()
                .register::<FlattenedStructRename>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("export type RenamedFlattenedStruct = "),
        "expected flattened struct container rename to be honored, got:\n{ts}"
    );
    assert!(
        !ts.contains("FlattenedStructRename"),
        "the original (un-renamed) struct name should not appear, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "ReferencedEnumNew")]
enum ReferencedEnum {
    A,
    B(String),
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct ReferencingStruct {
    field: ReferencedEnum,
    opt: Option<ReferencedEnum>,
}

/// References from other types must resolve to the *renamed* enum name.
#[test]
fn references_use_renamed_enum_name() {
    let ts = Typescript::default()
        .export(
            &Types::default()
                .register::<ReferencedEnum>()
                .register::<ReferencingStruct>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("field: ReferencedEnumNew,") && ts.contains("opt?: ReferencedEnumNew | null,"),
        "expected references to use the renamed enum name, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "RenamedGenericEnum")]
enum GenericEnumRename<T> {
    Value(T),
    Empty,
}

/// Container rename must also apply to generic enums, matching how generic
/// structs already behave.
#[test]
fn generic_enum_container_rename_is_honored() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<GenericEnumRename<i32>>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("RenamedGenericEnum"),
        "expected generic enum container rename to be honored, got:\n{ts}"
    );
    assert!(
        !ts.contains("GenericEnumRename"),
        "the original (un-renamed) generic enum name should not appear, got:\n{ts}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "CollidingStructName")]
struct CollidingStructA {
    a: i32,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "CollidingStructName")]
struct CollidingStructB {
    b: i32,
}

/// Control test: two distinct structs renamed to the same name are caught as
/// a duplicate export name.
#[test]
fn struct_container_rename_collision_is_rejected() {
    let err = Typescript::default()
        .export(
            &Types::default()
                .register::<CollidingStructA>()
                .register::<CollidingStructB>(),
            specta_serde::Format,
        )
        .expect_err("two structs renamed to the same name should collide");

    assert!(err.to_string().contains("CollidingStructName"));
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "CollidingEnumName")]
enum CollidingEnumA {
    A,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "CollidingEnumName")]
enum CollidingEnumB {
    B,
}

/// The enum equivalent of `struct_container_rename_collision_is_rejected`:
/// two distinct enums renamed to the same name must be rejected identically.
#[test]
fn enum_container_rename_collision_is_rejected() {
    let err = Typescript::default()
        .export(
            &Types::default()
                .register::<CollidingEnumA>()
                .register::<CollidingEnumB>(),
            specta_serde::Format,
        )
        .expect_err("two enums renamed to the same name should collide");

    assert!(err.to_string().contains("CollidingEnumName"));
}

/// A container-level type override replaces the shape but not the declaration's
/// metadata. The serde rename applies to the exported name even though the
/// resulting datatype is no longer a struct or an enum.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, type = String)]
#[serde(rename = "WireName")]
struct RenamedOverride(u32);

#[test]
fn a_container_override_keeps_the_container_rename() {
    let ts = Typescript::default()
        .export(
            &Types::default().register::<RenamedOverride>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(ts.contains("export type WireName = string;"), "{ts}");
    assert!(!ts.contains("RenamedOverride"), "{ts}");
}

/// A container rename must survive a `#[specta(type = ..)]` override for a
/// generic type too. Generic instantiations record declaration attributes
/// through a different derive path from plain types, and that path stored
/// them as `&str` while readers ask for `String`, so the rename was silently
/// dropped.
#[test]
fn generic_type_override_keeps_the_container_rename() {
    #[derive(Type, Serialize)]
    #[specta(collect = false)]
    #[specta(type = String)]
    #[serde(rename = "RenamedGenericOverride")]
    struct Generic<T> {
        #[allow(dead_code)]
        value: T,
    }

    let ts = Typescript::default()
        .export(
            &Types::default().register::<Generic<u32>>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(
        ts.contains("export type RenamedGenericOverride = string;"),
        "{ts}"
    );
    assert!(!ts.contains("export type Generic"), "{ts}");
}

/// The container attributes of an overridden type are recorded on its
/// declaration with their real value types, not only as strings, and the
/// override no longer keeps a type off the `define_named` fast path.
#[test]
fn override_declaration_attributes_keep_their_value_types() {
    #[derive(Type, Serialize)]
    #[specta(collect = false, type = String)]
    #[serde(rename = "TypedAttrsWire", deny_unknown_fields)]
    struct TypedAttrs {
        #[allow(dead_code)]
        value: u32,
    }

    let types = Types::default().register::<TypedAttrs>();
    let ndt = types
        .iter_sorted()
        .find(|ndt| ndt.name == "TypedAttrs")
        .expect("TypedAttrs is registered");

    assert_eq!(
        ndt.attributes
            .get_as::<String>("serde:container:rename_serialize")
            .map(String::as_str),
        Some("TypedAttrsWire")
    );
    assert_eq!(
        ndt.attributes
            .get_as::<bool>("serde:container:deny_unknown_fields"),
        Some(&true)
    );
}

/// An override fixes the wire shape, so a serde conversion on the same type is
/// recorded as written but its type is not resolved: resolving it would
/// register and export a declaration nothing references.
#[test]
fn override_does_not_export_its_conversion_type() {
    #[derive(Type, Serialize, Clone)]
    #[specta(collect = false)]
    struct ConversionTarget {
        x: u32,
    }

    #[derive(Type, Serialize, Clone)]
    #[specta(collect = false, type = String)]
    #[serde(rename = "ConvertedWire", into = "ConversionTarget")]
    struct Converted {
        #[allow(dead_code)]
        value: u32,
    }

    impl From<Converted> for ConversionTarget {
        fn from(_: Converted) -> Self {
            Self { x: 0 }
        }
    }

    #[derive(Type, Serialize, Clone)]
    #[specta(collect = false, type = Vec<T>)]
    #[serde(rename = "ConvertedGenericWire", into = "Vec<T>")]
    struct ConvertedGeneric<T: Clone> {
        value: T,
    }

    impl<T: Clone> From<ConvertedGeneric<T>> for Vec<T> {
        fn from(value: ConvertedGeneric<T>) -> Self {
            vec![value.value]
        }
    }

    let ts = Typescript::default()
        .export(
            &Types::default()
                .register::<Converted>()
                .register::<ConvertedGeneric<u32>>(),
            specta_serde::Format,
        )
        .expect("export should succeed");

    assert!(ts.contains("export type ConvertedWire = string;"), "{ts}");
    assert!(
        ts.contains("export type ConvertedGenericWire<T> = T[];"),
        "{ts}"
    );
    assert!(!ts.contains("ConversionTarget"), "{ts}");
}

/// An overridden type keeps its container attributes on the declaration, so a
/// per-phase container rename has to split it just like a plain struct even
/// though the replacement body has no phases of its own.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, type = String)]
#[serde(rename(serialize = "SerName", deserialize = "DeName"))]
struct SplitRename {
    #[allow(dead_code)]
    value: u32,
}

/// The plain-struct control for `SplitRename`.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename(serialize = "PlainSerName", deserialize = "PlainDeName"))]
struct PlainSplitRename {
    #[allow(dead_code)]
    value: u32,
}

#[test]
fn overridden_type_with_phase_rename_splits_like_a_struct() {
    let err = Typescript::default()
        .export(
            &Types::default().register::<SplitRename>(),
            specta_serde::Format,
        )
        .expect_err("a per-phase container rename still requires PhasesFormat");
    assert!(err.to_string().contains("SplitRename"), "{err}");

    let overridden = Typescript::default()
        .export(
            &Types::default().register::<SplitRename>(),
            specta_serde::PhasesFormat,
        )
        .expect("PhasesFormat should split the overridden type");

    assert!(
        overridden.contains("export type SerName = string;")
            && overridden.contains("export type DeName = string;"),
        "expected one declaration per authored phase name, got:\n{overridden}"
    );
    assert!(
        overridden.contains("export type SplitRename = SerName | DeName;"),
        "expected the phase wrapper to reference both halves, got:\n{overridden}"
    );

    let plain = Typescript::default()
        .export(
            &Types::default().register::<PlainSplitRename>(),
            specta_serde::PhasesFormat,
        )
        .expect("the plain struct splits");

    assert!(
        plain.contains("export type PlainSerName = ")
            && plain.contains("export type PlainDeName = ")
            && plain.contains("export type PlainSplitRename = PlainSerName | PlainDeName;"),
        "expected the plain struct to name its halves the same way, got:\n{plain}"
    );
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct SplitRenameHolder {
    value: SplitRename,
}

/// A field of the overridden type resolves to the half matching the phase it
/// is rendered for.
#[test]
fn a_split_overridden_type_is_referenced_by_phase() {
    let ts = Typescript::default()
        .export(
            &Types::default()
                .register::<SplitRename>()
                .register::<SplitRenameHolder>(),
            specta_serde::PhasesFormat,
        )
        .expect("PhasesFormat should export the holder");

    assert!(
        ts.contains("export type SplitRenameHolder_Serialize = {")
            && ts.contains("value: SerName,"),
        "expected the serialize half to reference the serialize phase, got:\n{ts}"
    );
    assert!(
        ts.contains("export type SplitRenameHolder_Deserialize = {")
            && ts.contains("value: DeName,"),
        "expected the deserialize half to reference the deserialize phase, got:\n{ts}"
    );
}
