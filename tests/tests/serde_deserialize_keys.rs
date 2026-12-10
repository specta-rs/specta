// `specta_serde::deserialize_keys`: the top-level keys serde reads when it
// deserializes a struct, which a query-string or form consumer needs exactly.

use std::{collections::HashMap, fmt::Write as _};

use serde::{
    Deserialize, Deserializer,
    de::{self, DeserializeOwned, Visitor},
};
use specta::{Type, Types};
use specta_serde::{DeserializeKeys, ValueKind, deserialize_keys};

fn keys_of<T: Type>() -> DeserializeKeys {
    let mut types = Types::default();
    let dt = T::definition(&mut types);
    deserialize_keys(&types, &dt).expect("the fixture's serde attributes are well formed")
}

fn render(keys: &DeserializeKeys) -> String {
    let mut out = String::new();
    let all = keys
        .keys
        .iter()
        .map(|key| ("", key))
        .chain(keys.shadowed.iter().map(|key| ("shadowed: ", key)))
        .chain(keys.rejected.iter().map(|key| ("rejected: ", key)));
    for (prefix, key) in all {
        let value = match key.value {
            ValueKind::Single => "single",
            ValueKind::Sequence => "sequence",
            ValueKind::Other => "other",
            _ => "unknown",
        };
        let _ = write!(out, "{prefix}{} ({value}", key.name);
        if key.optional {
            out.push_str(", optional");
        }
        if key.ty.is_none() {
            out.push_str(", no type");
        }
        out.push(')');
        if !key.aliases.is_empty() {
            let _ = write!(out, " aliases {}", key.aliases.join(", "));
        }
        if !key.through.is_empty() {
            let _ = write!(out, " through {}", key.through.join("."));
        }
        out.push('\n');
    }
    for reason in &keys.open {
        let _ = writeln!(out, "open: {reason}");
    }
    if keys.deny_unknown_fields {
        out.push_str("deny_unknown_fields\n");
    }
    out
}

/// vegify's catalog page, as `GET /api/content/recipes` deserializes it.
#[derive(Type, Deserialize, Default)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase", default)]
struct Page {
    sort: Sort,
    cursor: Option<String>,
    cursor_name: Option<String>,
    limit: Option<u32>,
    initial: Option<String>,
}

#[derive(Type, Deserialize, Default)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase")]
enum Sort {
    #[default]
    Newest,
    Oldest,
    NameAsc,
    NameDesc,
}

/// A low-latency HLS playlist request's delivery directives.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct BlockingReload {
    #[serde(rename = "_HLS_msn")]
    msn: Option<u64>,
    #[serde(rename = "_HLS_part")]
    part: Option<u64>,
    #[serde(rename = "_HLS_skip")]
    skip: Option<Skip>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
enum Skip {
    #[serde(rename = "YES")]
    Yes,
    #[serde(rename = "v2")]
    V2,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Search {
    q: String,
    #[serde(alias = "p", alias = "pg")]
    page: Option<u32>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Outer {
    a: u32,
    #[serde(flatten)]
    inner: Inner,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(rename_all = "kebab-case")]
struct Inner {
    b_value: u32,
    #[serde(flatten)]
    deeper: Deeper,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Deeper {
    c: Option<u32>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct WithOptionalFlatten {
    a: u32,
    #[serde(flatten)]
    extra: Option<Extra>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Extra {
    x: u32,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct OpenMap {
    a: u32,
    #[serde(flatten)]
    rest: HashMap<String, String>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct FlattenedEnum {
    a: u32,
    #[serde(flatten)]
    by: Lookup,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
enum Lookup {
    ById(u64),
    ByName(String),
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Skips {
    a: u32,
    #[serde(skip)]
    b: u32,
    #[serde(skip_deserializing)]
    c: u32,
    #[specta(skip)]
    d: Option<bool>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Paged<T> {
    #[serde(flatten)]
    filter: T,
    page: Option<u32>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct TagFilter {
    tag: Vec<String>,
    kind: Option<Sort>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Node {
    a: u32,
    #[serde(flatten)]
    next: Option<Box<Node>>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(deny_unknown_fields)]
struct Strict {
    a: u32,
}

// `deny_unknown_fields` on a flattened plain struct never fires: serde only
// hands it its own fields, so the parent still ignores unknown keys.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct DenyInFlatten {
    a: u32,
    #[serde(flatten)]
    strict: Strict,
}

fn upper<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer).map(|value| value.map(|s| s.to_uppercase()))
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct Id(String);

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Values {
    id: Id,
    ids: Vec<Id>,
    lookup: Lookup,
    pair: (u32, u32),
    #[serde(deserialize_with = "upper")]
    shout: Option<String>,
    #[specta(type = String)]
    overridden: u64,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct PageWire {
    from_wire: String,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(from = "PageWire")]
struct PageFrom {
    value: String,
}

impl From<PageWire> for PageFrom {
    fn from(wire: PageWire) -> Self {
        Self {
            value: wire.from_wire,
        }
    }
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[specta(type = String)]
struct OverriddenContainer {
    a: u32,
}

// An override naming a struct with named fields must not have that struct's
// keys reported as the ones serde reads: serde reads `a`, not `x`.
// https://github.com/specta-rs/specta/pull/669
#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[specta(type = Extra)]
struct OverriddenToStruct {
    a: u32,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct FlattenOverriddenToStruct {
    b: u32,
    #[serde(flatten)]
    inner: OverriddenToStruct,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct OverriddenFlatten {
    a: u32,
    #[serde(flatten)]
    #[specta(type = HashMap<String, String>)]
    rest: Extra,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Tuple(u32, u32);

// serde reads a newtype through `deserialize_newtype_struct`, which formats
// forward to the inner value, so it needs no `transparent`.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct UserId(u32);

// A tuple struct with a skipped field is not a newtype: serde reads a
// one-element sequence.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct SkipTuple(u32, #[serde(skip)] u32);

// serde still reads a variant Specta skips, so `Custom` needs more than a
// string.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
enum HiddenData {
    A,
    #[specta(skip)]
    #[allow(dead_code)]
    Custom(String),
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
enum HiddenUnit {
    A,
    #[specta(skip)]
    B,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Newtypes {
    id: UserId,
    ids: Vec<UserId>,
    skip_tuple: SkipTuple,
    hidden_data: HiddenData,
    hidden_unit: HiddenUnit,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct WrapSkip(Extra, #[serde(skip)] ());

// Flattening a tuple struct that isn't a newtype makes serde ask for a tuple,
// which a flattened field can't supply, so its keys aren't listed.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct FlattenSkipTuple {
    a: u32,
    #[serde(flatten)]
    rest: WrapSkip,
}

// A field whose type has a container override reads the type's real shape,
// not the override body, so its value kind is unknown rather than `single`.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct FieldOfOverriddenContainer {
    x: OverriddenContainer,
}

// `#[specta(optional)]` only changes the exported type; serde still requires
// a non-`Option` field without a default.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct SpectaOptional {
    #[specta(optional)]
    required: i32,
    #[specta(optional)]
    nullable: Option<i32>,
}

// An inline reference carries the override body, so the override must still
// be reported: serde reads `a`, not `x`.
// https://github.com/specta-rs/specta/pull/669
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct InlineFlattenOverride {
    b: u32,
    #[serde(flatten)]
    #[specta(inline)]
    inner: OverriddenToStruct,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[specta(inline, type = Extra)]
struct InlineOverridden {
    a: u32,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct FlattenInlineOverridden {
    b: u32,
    #[serde(flatten)]
    inner: InlineOverridden,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct InlineFieldOverride {
    #[specta(inline)]
    x: OverriddenContainer,
}

// A transparent struct's inner field override hides the shape serde reads.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct Tags(#[specta(type = Vec<String>)] String);

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct Shouted(#[serde(deserialize_with = "upper")] Option<String>);

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct WrapOverridden {
    #[specta(type = Extra)]
    inner: Deeper,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct TransparentOverrides {
    tags: Tags,
    shouted: Shouted,
    #[serde(flatten)]
    wrapped: WrapOverridden,
}

fn extra<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Extra, D::Error> {
    Extra::deserialize(deserializer)
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct FlattenCodec {
    a: u32,
    #[serde(flatten, deserialize_with = "extra")]
    inner: Extra,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Extra2 {
    x: u32,
    y: u32,
}

// The parent's own `x` is read before the flattened struct sees it, even when
// declared after it.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct ShadowedByParent {
    #[serde(flatten)]
    inner: Extra,
    x: u32,
}

// A plain struct flattened first takes `x` out of the shared buffer.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct ShadowedBySibling {
    #[serde(flatten)]
    first: Extra,
    #[serde(flatten)]
    second: Extra2,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct MapStyle {
    x: u32,
    #[serde(flatten)]
    deeper: Deeper,
}

// A struct that flattens is read as a map and only borrows keys, so a later
// sibling still reads `x` too.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct BorrowedBySibling {
    #[serde(flatten)]
    first: MapStyle,
    #[serde(flatten)]
    second: Extra,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct AliasedChild {
    #[serde(alias = "q")]
    query: String,
    #[serde(alias = "pg")]
    page: u32,
}

// Only the spellings the parent reads are dropped from the child's key.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct PartlyShadowed {
    q: String,
    page: u32,
    #[serde(flatten)]
    child: AliasedChild,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(deny_unknown_fields)]
struct StrictB {
    b: u32,
}

// With nothing shadowed, the parent deserializes and ignores unknown keys.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct DenyPlainInFlatten {
    a: u32,
    #[serde(flatten)]
    strict: StrictB,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(deny_unknown_fields)]
struct StrictMap {
    b: u32,
    #[serde(flatten)]
    deeper: Deeper,
}

// A flattened struct that flattens in turn is read as a map, sees every
// leftover key and rejects the ones it doesn't read, so the whole input denies
// unknown keys.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct DenyMapInFlatten {
    a: u32,
    #[serde(flatten)]
    strict: StrictMap,
}

// Behind `Option` the rejection becomes `None`, which dropping an unknown key
// would still change.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct DenyMapInOptionalFlatten {
    a: u32,
    #[serde(flatten)]
    strict: Option<StrictMap>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Later {
    z: u32,
}

// `strict` is read as a map and sees `z` before `later` takes it, so it
// rejects `z`.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct DenyMapBeforeSibling {
    a: u32,
    #[serde(flatten)]
    strict: StrictMap,
    #[serde(flatten)]
    later: Later,
}

// Taken first, `z` never reaches `strict`.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct DenyMapAfterSibling {
    a: u32,
    #[serde(flatten)]
    later: Later,
    #[serde(flatten)]
    strict: StrictMap,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Borrowing {
    #[serde(alias = "z")]
    x: u32,
    #[serde(flatten)]
    deeper: Deeper,
}

// `borrowing` only borrows its keys from the root's buffer, so the root
// rejects them, even behind `Option`; `later` takes `z`, so the alias
// survives.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(deny_unknown_fields)]
struct DenyRootOverMap {
    a: u32,
    #[serde(flatten)]
    borrowing: Option<Borrowing>,
    #[serde(flatten)]
    later: Later,
}

type MaybeU32 = Option<u32>;

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct TransparentOption(Option<u32>);

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct NewtypeOption(Option<u32>);

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Generic<T> {
    v: T,
}

// serde reads a missing field as `None` whenever its type deserializes
// through an `Option`, however that is spelled, but not through a newtype.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct OptionSpellings {
    alias: MaybeU32,
    boxed: Box<Option<u32>>,
    transparent: TransparentOption,
    #[serde(flatten)]
    generic: Generic<Option<u32>>,
    newtype: NewtypeOption,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct NewtypeList(Vec<u32>);

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct TransparentList {
    items: Vec<u32>,
}

// `serde_html_form` fills neither an array nor a newtype from a repeated key.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Lists {
    array: [u32; 2],
    newtype: NewtypeList,
    transparent: TransparentList,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Chain<T> {
    #[serde(flatten)]
    next: T,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Holder<X> {
    k: u32,
    list: Vec<X>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct Link {
    w: u32,
    #[serde(flatten)]
    chain: Chain<Holder<Link>>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[specta(transparent)]
struct SpectaTransparentNamed {
    inner: Search,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[specta(transparent)]
struct SpectaTransparentTuple(Search);

// serde reads `SpectaTransparentNamed` as a struct with key `inner`, which the
// exported newtype hides, and the tuple struct as the newtype it is.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct SpectaTransparents {
    #[serde(flatten)]
    named: SpectaTransparentNamed,
    #[serde(flatten)]
    tuple: SpectaTransparentTuple,
}

fn one_or_many<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Ok(vec![String::deserialize(deserializer)?])
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct TransparentOverriddenOption {
    #[specta(type = String)]
    inner: Option<u32>,
}

// A `Phased` override states the shape serde deserializes, codec or not, but
// a missing key still depends on the real field type.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct PhasedOverrides {
    // Equal sides collapse to a plain override, which stays opaque.
    #[specta(type = specta_serde::Phased<Vec<String>, Vec<String>>)]
    #[serde(default)]
    collapsed: Vec<String>,
    #[specta(type = specta_serde::Phased<String, Vec<String>>)]
    tags: Vec<String>,
    #[specta(type = specta_serde::Phased<Vec<String>, String>)]
    #[serde(deserialize_with = "one_or_many")]
    one: Vec<String>,
    #[specta(type = specta_serde::Phased<String, Option<u32>>)]
    not_optional: u32,
    #[serde(flatten)]
    #[specta(type = specta_serde::Phased<String, Extra>)]
    extra: Extra,
    // The derive records the `Option` declaration under the override.
    wrapped: TransparentOverriddenOption,
}

// Flattened through a `Phased` override, the field's own declaration still
// decides whether it is an `Option`, whatever the deserialize side says.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct PhasedFlattenOptions {
    #[serde(flatten)]
    #[specta(type = specta_serde::Phased<String, Extra>)]
    real_option: Option<Extra>,
    #[serde(flatten)]
    #[specta(type = specta_serde::Phased<String, Option<StrictB>>)]
    phased_option: StrictB,
    #[serde(flatten)]
    #[specta(type = specta_serde::Phased<String, Option<Option<Later>>>)]
    nested_option: Later,
}

// The `Option` around `strict` turns its rejection of `z` into `None`.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct PhasedOptionalDeny {
    #[serde(flatten)]
    #[specta(type = specta_serde::Phased<String, StrictMap>)]
    strict: Option<StrictMap>,
    #[serde(flatten)]
    later: Later,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
struct Wrap<T>(T);

// Nested uses of one generic wrapper aren't recursion.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct NestedWrappers {
    option: Wrap<Wrap<Option<u32>>>,
    scalar: Wrap<Wrap<u32>>,
}

// serde ignores `default` on a flattened field, so `x` stays required.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct DefaultFlatten {
    a: u32,
    #[serde(default, flatten)]
    extra: Extra,
}

// serde reads a root newtype struct as its inner struct.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct NewtypeRoot(Search);

#[test]
fn deserialize_keys_for_each_shape() {
    let cases = [
        ("page", keys_of::<Page>()),
        ("blocking_reload", keys_of::<BlockingReload>()),
        ("alias", keys_of::<Search>()),
        ("nested_flatten", keys_of::<Outer>()),
        ("optional_flatten", keys_of::<WithOptionalFlatten>()),
        ("flattened_map", keys_of::<OpenMap>()),
        ("flattened_enum", keys_of::<FlattenedEnum>()),
        ("skips", keys_of::<Skips>()),
        ("generic_flatten", keys_of::<Paged<TagFilter>>()),
        ("cycle", keys_of::<Node>()),
        ("deny_unknown_fields", keys_of::<Strict>()),
        ("deny_unknown_fields_in_flatten", keys_of::<DenyInFlatten>()),
        ("values", keys_of::<Values>()),
        ("from_conversion", keys_of::<PageFrom>()),
        ("overridden_container", keys_of::<OverriddenContainer>()),
        ("overridden_to_struct", keys_of::<OverriddenToStruct>()),
        (
            "flatten_overridden_to_struct",
            keys_of::<FlattenOverriddenToStruct>(),
        ),
        ("overridden_flatten", keys_of::<OverriddenFlatten>()),
        ("tuple", keys_of::<Tuple>()),
        ("newtypes", keys_of::<Newtypes>()),
        ("flatten_skip_tuple", keys_of::<FlattenSkipTuple>()),
        (
            "field_of_overridden_container",
            keys_of::<FieldOfOverriddenContainer>(),
        ),
        ("specta_optional", keys_of::<SpectaOptional>()),
        (
            "inline_flatten_override",
            keys_of::<InlineFlattenOverride>(),
        ),
        (
            "flatten_inline_overridden",
            keys_of::<FlattenInlineOverridden>(),
        ),
        ("inline_field_override", keys_of::<InlineFieldOverride>()),
        ("transparent_overrides", keys_of::<TransparentOverrides>()),
        ("flatten_codec", keys_of::<FlattenCodec>()),
        ("shadowed_by_parent", keys_of::<ShadowedByParent>()),
        ("shadowed_by_sibling", keys_of::<ShadowedBySibling>()),
        ("borrowed_by_sibling", keys_of::<BorrowedBySibling>()),
        ("partly_shadowed", keys_of::<PartlyShadowed>()),
        ("deny_plain_in_flatten", keys_of::<DenyPlainInFlatten>()),
        ("deny_map_in_flatten", keys_of::<DenyMapInFlatten>()),
        (
            "deny_map_in_optional_flatten",
            keys_of::<DenyMapInOptionalFlatten>(),
        ),
        ("deny_map_before_sibling", keys_of::<DenyMapBeforeSibling>()),
        ("deny_map_after_sibling", keys_of::<DenyMapAfterSibling>()),
        ("deny_root_over_map", keys_of::<DenyRootOverMap>()),
        ("default_flatten", keys_of::<DefaultFlatten>()),
        ("option_spellings", keys_of::<OptionSpellings>()),
        ("lists", keys_of::<Lists>()),
        // `Chain<Holder<Link>>` inside `Chain<Link>` looks like unbounded
        // recursion through growing generics, though serde's chain ends.
        ("growing_generics", keys_of::<Chain<Link>>()),
        ("specta_transparent", keys_of::<SpectaTransparents>()),
        ("phased_overrides", keys_of::<PhasedOverrides>()),
        ("phased_flatten_options", keys_of::<PhasedFlattenOptions>()),
        ("phased_optional_deny", keys_of::<PhasedOptionalDeny>()),
        ("nested_wrappers", keys_of::<NestedWrappers>()),
        ("newtype_root", keys_of::<NewtypeRoot>()),
    ];
    let mut out = String::new();
    for (name, keys) in &cases {
        let _ = writeln!(out, "## {name}\n{}", render(keys));
    }
    insta::assert_snapshot!("deserialize-keys-shapes", out);
}

// Pins the serde behavior the `newtypes` and `flatten_skip_tuple` snapshots
// rely on.
#[test]
fn newtypes_match_serde() {
    assert!(serde_json::from_str::<UserId>("5").is_ok());
    assert!(serde_json::from_str::<SkipTuple>("5").is_err());
    assert!(serde_json::from_str::<SkipTuple>("[5]").is_ok());
    assert!(serde_json::from_str::<FlattenSkipTuple>(r#"{"a":1,"x":2}"#).is_err());
    assert!(serde_json::from_str::<HiddenData>(r#"{"Custom":"c"}"#).is_ok());
}

// Pins the serde behavior the `deny_unknown_fields` snapshots rely on.
#[test]
fn deny_unknown_fields_in_flatten_matches_serde() {
    let junk = r#"{"a":1,"b":2,"c":3,"junk":4}"#;
    assert!(serde_json::from_str::<DenyPlainInFlatten>(r#"{"a":1,"b":2,"junk":4}"#).is_ok());
    assert!(serde_json::from_str::<DenyMapInFlatten>(junk).is_err());
    assert!(serde_json::from_str::<DenyMapInFlatten>(r#"{"a":1,"b":2,"c":3}"#).is_ok());
    let optional = serde_json::from_str::<DenyMapInOptionalFlatten>(junk)
        .expect("the rejection becomes `None`");
    assert!(optional.strict.is_none());
}

// Pins the serde behavior the `option_spellings`, `lists`, `growing_generics`
// and `specta_transparent` snapshots rely on.
#[test]
fn optionality_values_and_wrappers_match_serde() {
    assert!(serde_json::from_str::<OptionSpellings>(r#"{"newtype":null}"#).is_ok());
    assert!(serde_json::from_str::<OptionSpellings>("{}").is_err());

    assert!(
        serde_json::from_str::<Lists>(r#"{"array":[1,2],"newtype":[1],"transparent":[1]}"#).is_ok()
    );
    #[derive(Deserialize)]
    struct Repeated {
        transparent: TransparentList,
    }
    assert!(serde_html_form::from_str::<Repeated>("transparent=1&transparent=2").is_ok());
    #[derive(Deserialize)]
    struct RepeatedNewtype {
        _newtype: NewtypeList,
    }
    assert!(serde_html_form::from_str::<RepeatedNewtype>("_newtype=1&_newtype=2").is_err());
    #[derive(Deserialize)]
    struct RepeatedArray {
        _array: [u32; 2],
    }
    assert!(serde_html_form::from_str::<RepeatedArray>("_array=1&_array=2").is_err());

    assert!(serde_json::from_str::<Chain<Link>>(r#"{"w":1,"k":2,"list":[]}"#).is_ok());
    assert!(serde_json::from_str::<Chain<Link>>(r#"{"w":1,"list":[]}"#).is_err());

    #[derive(Deserialize)]
    struct Tags {
        #[serde(rename = "tags")]
        _tags: Vec<String>,
    }
    assert!(serde_html_form::from_str::<Tags>("tags=a&tags=b").is_ok());
    let phased = r#"{"tags":[],"one":"a","not_optional":1,"x":2}"#;
    assert!(serde_json::from_str::<PhasedOverrides>(phased).is_ok());
    assert!(serde_json::from_str::<PhasedOverrides>(r#"{"tags":[],"one":"a","x":2}"#).is_err());
    assert!(
        serde_json::from_str::<PhasedOverrides>(r#"{"tags":[],"one":"a","not_optional":1}"#)
            .is_err()
    );

    assert!(serde_json::from_str::<PhasedFlattenOptions>("{}").is_err());
    assert!(serde_json::from_str::<PhasedFlattenOptions>(r#"{"b":1}"#).is_err());
    assert!(serde_json::from_str::<PhasedFlattenOptions>(r#"{"b":1,"z":2}"#).is_ok());
    let deny = serde_json::from_str::<PhasedOptionalDeny>(r#"{"b":1,"c":2,"z":3}"#)
        .expect("the rejection becomes `None`");
    assert!(deny.strict.is_none());
    assert!(serde_json::from_str::<NestedWrappers>(r#"{"scalar":1}"#).is_ok());
    #[derive(Deserialize)]
    struct Scalar {
        _scalar: Wrap<Wrap<u32>>,
    }
    assert!(serde_html_form::from_str::<Scalar>("_scalar=1").is_ok());

    let search = r#""q":"rust","pg":2"#;
    assert!(
        serde_json::from_str::<SpectaTransparents>(&format!(
            r#"{{"inner":{{{search}}},{search}}}"#
        ))
        .is_ok()
    );
    assert!(serde_json::from_str::<SpectaTransparents>(&format!("{{{search}}}")).is_err());
}

// Pins the serde behavior the `shadowed_by_*`, `borrowed_by_sibling` and
// `partly_shadowed` snapshots rely on.
#[test]
fn shadowing_matches_serde() {
    assert!(serde_json::from_str::<ShadowedByParent>(r#"{"x":1}"#).is_err());
    assert!(serde_json::from_str::<ShadowedBySibling>(r#"{"x":1,"y":2}"#).is_err());
    assert!(serde_json::from_str::<BorrowedBySibling>(r#"{"x":1}"#).is_ok());
    let partly = r#""q":"a","page":1,"pg":2"#;
    assert!(serde_json::from_str::<PartlyShadowed>(&format!("{{{partly}}}")).is_err());
    assert!(
        serde_json::from_str::<PartlyShadowed>(&format!(r#"{{{partly},"query":"b"}}"#)).is_ok()
    );
}

// Pins the serde behavior the `rejected` snapshots rely on.
#[test]
fn deny_unknown_fields_rejects_borrowed_keys_like_serde() {
    let all = r#"{"a":1,"b":2,"c":3,"z":4}"#;
    assert!(serde_json::from_str::<DenyMapBeforeSibling>(all).is_err());
    assert!(serde_json::from_str::<DenyMapAfterSibling>(all).is_ok());
    assert!(serde_json::from_str::<DenyRootOverMap>(r#"{"a":1,"z":4}"#).is_ok());
    assert!(serde_json::from_str::<DenyRootOverMap>(r#"{"a":1,"x":2,"z":4}"#).is_err());
    assert!(serde_json::from_str::<DenyRootOverMap>(r#"{"a":1,"c":3,"z":4}"#).is_err());
}

// Pins the serde behavior the `default_flatten` and `newtype_root` snapshots
// rely on.
#[test]
fn default_flatten_and_newtype_root_match_serde() {
    assert!(serde_json::from_str::<DefaultFlatten>(r#"{"a":1}"#).is_err());
    assert!(serde_json::from_str::<DefaultFlatten>(r#"{"a":1,"x":2}"#).is_ok());
    assert!(serde_json::from_str::<NewtypeRoot>(r#"{"q":"rust","pg":2}"#).is_ok());
}

macro_rules! rename_all_fixtures {
    ($($ident:ident => $rule:literal),* $(,)?) => {
        $(
            #[derive(Type, Deserialize)]
            #[specta(collect = false)]
            #[serde(rename_all = $rule)]
            struct $ident {
                user_id: u32,
                html2text: u32,
                x: u32,
                #[serde(rename = "Kept_As-Is")]
                renamed: u32,
                #[serde(alias = "old_name")]
                new_name: u32,
            }
        )*

        fn rename_all_cases() -> Vec<(&'static str, DeserializeKeys)> {
            vec![$(($rule, keys_of::<$ident>())),*]
        }
    };
}

rename_all_fixtures! {
    Lower => "lowercase",
    Upper => "UPPERCASE",
    Pascal => "PascalCase",
    Camel => "camelCase",
    Snake => "snake_case",
    ScreamingSnake => "SCREAMING_SNAKE_CASE",
    Kebab => "kebab-case",
    ScreamingKebab => "SCREAMING-KEBAB-CASE",
}

#[test]
fn deserialize_keys_under_every_rename_all_rule() {
    let mut out = String::new();
    for (rule, keys) in rename_all_cases() {
        let _ = writeln!(out, "## {rule}\n{}", render(&keys));
    }
    insta::assert_snapshot!("deserialize-keys-rename-all", out);
}

/// The keys, aliases included, serde_derive hands `deserialize_struct` for a
/// struct that doesn't flatten, which is exactly what it accepts.
fn serde_fields<T: DeserializeOwned>() -> &'static [&'static str] {
    #[derive(Debug)]
    struct Fields(Option<&'static [&'static str]>);

    impl std::fmt::Display for Fields {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("stopped")
        }
    }

    impl std::error::Error for Fields {}

    impl de::Error for Fields {
        fn custom<T: std::fmt::Display>(_: T) -> Self {
            Self(None)
        }
    }

    struct Recorder;

    impl<'de> Deserializer<'de> for Recorder {
        type Error = Fields;

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Fields> {
            Err(Fields(None))
        }

        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Fields> {
            Err(Fields(Some(fields)))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
            byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map enum
            identifier ignored_any
        }
    }

    match T::deserialize(Recorder) {
        Err(Fields(Some(fields))) => fields,
        _ => panic!(
            "{} isn't read as a plain struct",
            std::any::type_name::<T>()
        ),
    }
}

fn assert_keys_match_serde<T: Type + DeserializeOwned>() {
    let keys = keys_of::<T>();
    assert!(keys.open.is_empty(), "{}", std::any::type_name::<T>());
    let mut listed: Vec<_> = keys
        .keys
        .iter()
        .flat_map(|key| {
            std::iter::once(key.name.as_str()).chain(key.aliases.iter().map(String::as_str))
        })
        .collect();
    let mut serde = serde_fields::<T>().to_vec();
    listed.sort_unstable();
    serde.sort_unstable();
    assert_eq!(listed, serde, "{}", std::any::type_name::<T>());
}

// Pins the spellings in the snapshots of structs that don't flatten to the
// ones serde_derive accepts, across renames, aliases, skips and conversions.
#[test]
fn plain_struct_keys_match_serde() {
    assert_keys_match_serde::<Page>();
    assert_keys_match_serde::<BlockingReload>();
    assert_keys_match_serde::<Search>();
    assert_keys_match_serde::<Skips>();
    assert_keys_match_serde::<Values>();
    assert_keys_match_serde::<PageFrom>();
    assert_keys_match_serde::<SpectaOptional>();
    assert_keys_match_serde::<Lower>();
    assert_keys_match_serde::<Upper>();
    assert_keys_match_serde::<Pascal>();
    assert_keys_match_serde::<Camel>();
    assert_keys_match_serde::<Snake>();
    assert_keys_match_serde::<ScreamingSnake>();
    assert_keys_match_serde::<Kebab>();
    assert_keys_match_serde::<ScreamingKebab>();
}
