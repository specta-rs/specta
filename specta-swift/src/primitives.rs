//! Primitive type conversion from Rust to Swift.

use std::borrow::Cow;

use specta::{
    Format, Types,
    datatype::{
        DataType, Deprecated, Enum, Field, Fields, Generic, GenericDefinition, NamedDataType,
        NamedFields, NamedReferenceType, Primitive, Reference, Struct, UnnamedFields, Variant,
    },
};

use crate::error::Error;
use crate::swift::{GenericStyle, Swift};

fn string_literal_raw_value(dt: &DataType) -> Option<&str> {
    let DataType::Enum(literal_enum) = dt else {
        return None;
    };

    let [(raw_value, literal_variant)] = literal_enum.variants.as_slice() else {
        return None;
    };

    match &literal_variant.fields {
        Fields::Unit => Some(raw_value.as_ref()),
        Fields::Unnamed(fields) => {
            let [field] = fields.fields.as_slice() else {
                return None;
            };

            string_literal_raw_value(field.ty.as_ref()?)
        }
        Fields::Named(fields) => {
            let [(_, field)] = fields.fields.as_slice() else {
                return None;
            };

            string_literal_raw_value(field.ty.as_ref()?)
        }
    }
}

fn enum_string_raw_value(variant: &Variant) -> Option<&str> {
    let payload = match &variant.fields {
        Fields::Unnamed(fields) => {
            let [field] = fields.fields.as_slice() else {
                return None;
            };

            field.ty.as_ref()?
        }
        Fields::Named(fields) => {
            let [(_, field)] = fields.fields.as_slice() else {
                return None;
            };

            field.ty.as_ref()?
        }
        Fields::Unit => return None,
    };

    string_literal_raw_value(payload)
}

fn resolved_string_enum(e: &Enum) -> Option<Vec<(&str, &str)>> {
    e.variants
        .iter()
        .map(|(variant_name, variant)| {
            enum_string_raw_value(variant).map(|raw| (variant_name.as_ref(), raw))
        })
        .collect()
}

/// The payload of an externally tagged variant, which `specta-serde` wraps in
/// a single field keyed by the variant's wire name.
///
/// Only an enum carrying `specta_serde:enum_repr_rewritten` has that shape.
/// Elsewhere a lone field that shares the variant's name is a genuine struct
/// field, and a rewritten struct variant keeps its own fields inside the
/// wrapper, so neither may be unwrapped by name.
fn serde_variant_payload<'a>(
    e: &Enum,
    variant_name: &str,
    variant: &'a Variant,
) -> Option<&'a DataType> {
    if !e
        .attributes
        .contains_key("specta_serde:enum_repr_rewritten")
        || is_untagged(e)
    {
        return None;
    }

    let Fields::Named(fields) = &variant.fields else {
        return None;
    };

    let [(payload_name, payload_field)] = fields.fields.as_slice() else {
        return None;
    };

    (payload_name == variant_name)
        .then_some(payload_field.ty.as_ref())
        .flatten()
}

/// Whether the enum is `#[serde(untagged)]`, which `specta-serde` marks but
/// leaves in place: every variant keeps its own fields and no tag is written.
fn is_untagged(e: &Enum) -> bool {
    e.attributes.contains_key("serde:container:untagged")
}

/// How serde writes a variant of an untagged enum: the bare payload.
enum UntaggedPayload<'a> {
    /// A unit variant, written as `null`.
    Null,
    /// A newtype variant, written as its value.
    Value(&'a DataType),
    /// A tuple variant, written as an array of its live elements.
    Sequence(Vec<&'a DataType>),
    /// A struct variant, written as the object of its `…Data` wrapper struct.
    Object,
}

fn untagged_payload<'a>(
    e: &Enum,
    variant_name: &str,
    variant: &'a Variant,
) -> Result<UntaggedPayload<'a>, Error> {
    match &variant.fields {
        Fields::Unit => Ok(UntaggedPayload::Null),
        Fields::Unnamed(fields) => {
            let live = fields
                .fields
                .iter()
                .filter_map(|field| field.ty.as_ref())
                .collect::<Vec<_>>();
            match (fields.fields.len(), live.as_slice()) {
                // `specta-serde` lowers a unit variant to an empty tuple.
                (1, [ty]) if is_untagged_null(ty) => Ok(UntaggedPayload::Null),
                (1, [ty]) => Ok(UntaggedPayload::Value(ty)),
                // serde writes a newtype whose field is skipped like a unit.
                (1, []) => Ok(UntaggedPayload::Null),
                _ => Ok(UntaggedPayload::Sequence(live)),
            }
        }
        Fields::Named(_) => match wrapper_fields(e, variant_name, variant) {
            Some(_) => Ok(UntaggedPayload::Object),
            None => Err(Error::UnsupportedType(format!(
                "untagged variant `{variant_name}` has no fields, which the Swift exporter \
                 cannot express"
            ))),
        },
    }
}

/// Whether an untagged newtype payload serializes as `null`.
fn is_untagged_null(ty: &DataType) -> bool {
    matches!(ty, DataType::Tuple(tuple) if tuple.elements.is_empty()) || is_unit_payload(ty)
}

/// A serde tag that `specta-serde` baked into a rewritten enum variant.
struct VariantTag<'a> {
    /// The wire key carrying the discriminant (serde's `tag`).
    key: &'a str,
    /// The string the discriminant must carry (the variant's serialized name).
    value: &'a str,
}

/// The fixed string a rewritten tag field carries, when the datatype is the
/// single-variant unit enum `specta-serde` synthesises for a serde tag.
///
/// The `enum_repr_rewritten` marker is required so a user-authored
/// single-variant unit enum (e.g. an inlined field type) is never mistaken for
/// a tag.
fn tag_literal_value(dt: &DataType) -> Option<&str> {
    let DataType::Enum(enm) = dt else {
        return None;
    };

    if !enm
        .attributes
        .contains_key("specta_serde:enum_repr_rewritten")
    {
        return None;
    }

    let [(value, variant)] = enm.variants.as_slice() else {
        return None;
    };

    matches!(variant.fields, Fields::Unit).then_some(value.as_ref())
}

/// Recover the serde tag from an internally or adjacently tagged variant.
///
/// `specta-serde` lowers both representations into a named field whose type is
/// a single-variant unit enum (a string literal). An externally tagged variant
/// keys its payload by the variant's own name instead, so a string-literal field
/// can only be a tag.
fn variant_tag<'a>(variant: &'a Variant) -> Option<VariantTag<'a>> {
    let Fields::Named(fields) = &variant.fields else {
        return None;
    };

    let mut tags = fields.fields.iter().filter_map(|(name, field)| {
        Some(VariantTag {
            key: name.as_ref(),
            value: tag_literal_value(field.ty.as_ref()?)?,
        })
    });

    let tag = tags.next()?;
    tags.next().is_none().then_some(tag)
}

/// A tagged variant's payload once its tag field is removed.
struct TaggedPayload<'a> {
    /// The payload fields, in declaration order.
    fields: Vec<(&'a str, &'a Field)>,
    /// The wire key the payload nests under when it is an adjacent variant's
    /// inline struct content.
    content_key: Option<&'a str>,
}

/// Split a tagged variant into its payload fields, dropping the tag.
fn tagged_payload<'a>(variant: &'a Variant, tag_key: &str) -> TaggedPayload<'a> {
    let Fields::Named(fields) = &variant.fields else {
        return TaggedPayload {
            fields: Vec::new(),
            content_key: None,
        };
    };

    let payload: Vec<(&str, &Field)> = fields
        .fields
        .iter()
        .filter(|(name, _)| name.as_ref() != tag_key)
        .map(|(name, field)| (name.as_ref(), field))
        .collect();

    // An adjacently tagged struct variant carries its payload as one inline
    // struct under the `content` key. The exporter has no name for that struct,
    // so hoist its fields into the wrapper and re-nest them on the wire.
    if let [(key, field)] = payload.as_slice()
        && let Some(DataType::Struct(strct)) = field.ty.as_ref()
        && let Fields::Named(named) = &strct.fields
    {
        return TaggedPayload {
            fields: named
                .fields
                .iter()
                .map(|(name, field)| (name.as_ref(), field))
                .collect(),
            content_key: Some(key),
        };
    }

    TaggedPayload {
        fields: payload,
        content_key: None,
    }
}

/// The Swift name of the struct generated to wrap a variant's named payload.
fn variant_wrapper_name(enum_name: &str, variant_name: &str) -> String {
    format!("{}{}Data", enum_name, to_pascal_case(variant_name))
}

/// The wrapper structs `export_type` will declare for a named enum, paired
/// with the variant that produces each one.
///
/// The caller uses these to reserve the generated names when validating the
/// file's top-level declarations: a wrapper shares the file's namespace and
/// must not shadow (or be shadowed by) an ordinary exported type.
pub(crate) fn variant_wrapper_names(
    exporter: &Swift,
    ndt: &specta::datatype::NamedDataType,
) -> Vec<(String, String)> {
    let Some(DataType::Enum(enm)) = &ndt.ty else {
        return Vec::new();
    };

    let enum_name = exporter.naming.convert(&ndt.name);
    enm.variants
        .iter()
        .filter(|(name, variant)| !variant.skip && wrapper_fields(enm, name, variant).is_some())
        .map(|(name, _)| (variant_wrapper_name(&enum_name, name), name.to_string()))
        .collect()
}

/// The named fields a variant's generated wrapper struct holds.
///
/// Returns `None` when the variant is not represented by a wrapper struct (its
/// case carries the payload type directly, or it is a unit case).
fn wrapper_fields<'a>(
    e: &Enum,
    variant_name: &str,
    variant: &'a Variant,
) -> Option<Vec<(&'a str, &'a Field)>> {
    if let Some(tag) = variant_tag(variant) {
        let payload = tagged_payload(variant, tag.key);
        return (payload.content_key.is_some() || !payload.fields.is_empty())
            .then_some(payload.fields);
    }

    let Fields::Named(fields) = &variant.fields else {
        return None;
    };

    if fields.fields.is_empty() {
        return None;
    }

    let wrapper = match serde_variant_payload(e, variant_name, variant) {
        Some(payload) => {
            let DataType::Struct(strct) = payload else {
                return None;
            };
            let Fields::Named(named) = &strct.fields else {
                return None;
            };
            named
                .fields
                .iter()
                .map(|(name, field)| (name.as_ref(), field))
                .collect::<Vec<_>>()
        }
        None => fields
            .fields
            .iter()
            .map(|(name, field)| (name.as_ref(), field))
            .collect(),
    };

    (!wrapper.is_empty()).then_some(wrapper)
}

/// Whether a variant serializes as a bare string under external tagging, which
/// serde does for unit variants.
fn is_external_unit_variant(variant: &Variant) -> bool {
    match &variant.fields {
        Fields::Unit => true,
        Fields::Unnamed(fields) => is_unit_like_newtype(fields),
        Fields::Named(_) => false,
    }
}

/// Whether a tuple variant is a newtype that serde writes like a unit variant:
/// its payload is a unit, or its only field is skipped.
fn is_unit_like_newtype(fields: &UnnamedFields) -> bool {
    matches!(fields.fields.as_slice(), [field] if field.ty.as_ref().is_none_or(is_unit_payload))
}

/// The types of a tuple variant's fields that reach the wire, without the ones
/// that are skipped.
fn live_unnamed(fields: &UnnamedFields) -> Vec<&DataType> {
    fields
        .fields
        .iter()
        .filter_map(|field| field.ty.as_ref())
        .collect()
}

/// Whether the field's exported datatype is nullable (`Option<T>`).
fn field_is_nullable_datatype(field: &Field) -> bool {
    matches!(field.ty.as_ref(), Some(DataType::Nullable(_)))
}

/// Whether the field was *declared* as `Option<T>`, which the derive records so
/// it survives a `#[specta(type = ...)]` override that hides the optionality
/// from the exported datatype.
fn field_rust_nullable(field: &Field) -> bool {
    field.attributes.contains_key("specta:nullable")
}

/// Whether serde treats the field as an `Option`, from either the exported
/// datatype or the declared Rust type behind an override.
fn field_nullable(field: &Field) -> bool {
    field_is_nullable_datatype(field) || field_rust_nullable(field)
}

/// Whether serde tolerates an absent key for the field on its own: it carries
/// `#[serde(default)]`, or its container does.
fn field_defaulted(field: &Field, container_default: bool) -> bool {
    container_default || field.attributes.contains_key("serde:field:default")
}

/// Whether the generated property is optional, which every codec branch that
/// reads a value into it depends on.
fn field_property_optional(field: &Field) -> bool {
    field_is_nullable_datatype(field) || field.optional || field_rust_nullable(field)
}

/// Whether serde may omit the key when encoding.
///
/// `#[serde(skip_serializing_if = ...)]` omits the field when it is nil. A
/// defaulted non-`Option` field is also omittable: Swift cannot know the Rust
/// default, so a nil value is only representable by dropping the key. An
/// `Option` (including one hidden behind a `#[specta(type = ...)]` override) is
/// *not* omittable -- serde writes it as `null`.
fn field_may_be_absent(field: &Field) -> bool {
    field
        .attributes
        .contains_key("specta_serde:serialize_omission")
        || (field.optional && !field_nullable(field))
}

/// Whether serde accepts an absent key when decoding, as opposed to requiring
/// it.
///
/// serde tolerates absence only for a field whose *declared Rust type* is
/// `Option<T>` (a missing key yields `None`) or a `#[serde(default)]`
/// field/struct. A bare `#[serde(skip_serializing_if = ...)]` does *not*: it
/// omits the key when serializing but still errors on the absent key when
/// deserializing. Nor does a `#[specta(type = Option<...>)]` override on a
/// non-`Option` field: it only changes the exported datatype, not what serde
/// accepts. `specta-serde` marks a `skip_serializing_if` field `optional`, so
/// this cannot key off `Field::optional` alone. A field whose property is not
/// optional must still `decode` (a `decodeIfPresent` would not fit the
/// property type).
fn field_may_be_absent_on_decode(field: &Field, container_default: bool) -> bool {
    field_property_optional(field)
        && (field_rust_nullable(field) || field_defaulted(field, container_default))
}

/// The `?` a generated property needs when a field tolerates absence but its
/// datatype is not already nullable (a `Nullable` renders as `T?` on its own,
/// so adding the marker would produce `T??`).
fn optional_suffix(field: &Field, ty: &DataType) -> &'static str {
    if field.optional && !matches!(ty, DataType::Nullable(_)) {
        "?"
    } else {
        ""
    }
}

/// The Swift type to decode a field as, unwrapping a `Nullable` so
/// `decodeIfPresent` produces the same optional the generated property expects.
fn field_decode_type(field: &Field) -> Option<&DataType> {
    match field.ty.as_ref()? {
        DataType::Nullable(inner) => Some(inner),
        ty => Some(ty),
    }
}

/// Whether a payload renders to nothing (`Void`, or an empty string), which no
/// `Codable` can carry.
fn payload_renders_empty(ty: &DataType) -> bool {
    match ty {
        DataType::Tuple(tuple) => tuple.elements.is_empty(),
        DataType::Struct(strct) => match &strct.fields {
            Fields::Unit => true,
            Fields::Unnamed(fields) => fields.fields.iter().all(|field| field.ty.is_none()),
            Fields::Named(fields) => fields.fields.iter().all(|(_, field)| field.ty.is_none()),
        },
        _ => false,
    }
}

/// Whether a payload datatype renders as something Swift's `Codable` cannot
/// carry: a Swift tuple, an unnamed struct (a tuple payload with an optional
/// element), or an empty payload.
///
/// An inlined reference (`#[specta(inline)]`) splices its target's body into a
/// type position, so it is checked as the type it renders as.
fn unsupported_payload(ty: &DataType) -> bool {
    match ty {
        DataType::Tuple(_) => true,
        DataType::Struct(strct) => match &strct.fields {
            Fields::Unit => true,
            Fields::Unnamed(_) => true,
            Fields::Named(fields) => fields.fields.iter().all(|(_, field)| field.ty.is_none()),
        },
        // `reference_to_swift` only splices an inline reference when it is not
        // an enum and not recursive; mirror that so a recursive inline
        // reference (rendered as the named type) is not rejected.
        DataType::Reference(Reference::Named(reference)) => match &reference.inner {
            NamedReferenceType::Inline { dt, .. }
                if !matches!(dt.as_ref(), DataType::Enum(_))
                    && !contains_recursive_reference(dt) =>
            {
                unsupported_payload(dt)
            }
            _ => false,
        },
        _ => false,
    }
}

/// Whether a generated wrapper field's datatype is one Swift's `Codable` cannot
/// carry.
fn unsupported_payload_field(field: &Field) -> bool {
    field.ty.as_ref().is_some_and(unsupported_payload)
}

/// The element types of a payload serde writes as a JSON array (a tuple
/// variant).
///
/// `specta-serde` lowers a tuple variant to a `Tuple`, or to a preserved-arity
/// unnamed struct once an element is optional; only the former is supported.
fn tuple_payload_elements<'a>(
    e: &Enum,
    variant_name: &str,
    variant: &'a Variant,
) -> Option<Vec<&'a DataType>> {
    let payload = match &variant.fields {
        Fields::Unnamed(fields) if fields.fields.len() > 1 => return Some(live_unnamed(fields)),
        Fields::Named(_) => serde_variant_payload(e, variant_name, variant)?,
        Fields::Unit | Fields::Unnamed(_) => return None,
    };

    match payload {
        DataType::Tuple(tuple) if !tuple.elements.is_empty() => {
            Some(tuple.elements.iter().collect())
        }
        _ => None,
    }
}

/// Render a Rust string as a Swift string literal.
fn swift_string_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render a declaration's docs as `///` lines at `indent`.
fn push_docs(out: &mut String, indent: &str, docs: &str) {
    for line in docs.trim().lines().map(str::trim_start) {
        out.push_str(indent);
        out.push_str("///");
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
}

/// Render a `#[deprecated]` as Swift's `@available(*, deprecated)` at `indent`.
fn push_deprecated(
    out: &mut String,
    indent: &str,
    deprecated: Option<&Deprecated>,
    fallback: &str,
) {
    let Some(deprecated) = deprecated else {
        return;
    };
    let message = deprecated
        .note
        .as_deref()
        .filter(|note| !note.trim().is_empty())
        .unwrap_or(fallback);
    out.push_str(&format!(
        "{indent}@available(*, deprecated, message: {})\n",
        swift_string_literal(message)
    ));
}

/// Render a field's docs and deprecation ahead of its property declaration.
///
/// `names_deprecated` is [`field_names_deprecated`]: the property's type names a
/// deprecated type, which warns unless the declaration is silenced.
fn push_field_metadata(out: &mut String, field: &Field, names_deprecated: bool) {
    push_docs(out, "    ", &field.docs);
    push_deprecated(
        out,
        "    ",
        field.deprecated.as_ref(),
        "This field is deprecated",
    );
    out.push_str(silence_deprecations(names_deprecated));
}

/// Whether a type names a deprecated type, directly or in a generic argument.
fn names_deprecated_type(types: &Types, ty: &DataType) -> bool {
    match ty {
        DataType::Primitive(_)
        | DataType::Generic(_)
        | DataType::Reference(Reference::Opaque(_)) => false,
        DataType::List(list) => names_deprecated_type(types, &list.ty),
        DataType::Map(map) => {
            names_deprecated_type(types, map.key_ty())
                || names_deprecated_type(types, map.value_ty())
        }
        DataType::Nullable(inner) => names_deprecated_type(types, inner),
        DataType::Struct(strct) => fields_name_deprecated_type(types, &strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter()
            .any(|(_, variant)| fields_name_deprecated_type(types, &variant.fields)),
        DataType::Tuple(tuple) => tuple
            .elements
            .iter()
            .any(|element| names_deprecated_type(types, element)),
        DataType::Intersection(elements) => elements
            .iter()
            .any(|element| names_deprecated_type(types, element)),
        DataType::Reference(Reference::Named(reference)) => {
            types
                .get(reference)
                .is_some_and(|ndt| ndt.deprecated.is_some())
                || match &reference.inner {
                    NamedReferenceType::Inline { dt, .. } => names_deprecated_type(types, dt),
                    NamedReferenceType::Reference { generics, .. } => generics
                        .iter()
                        .any(|(_, generic)| names_deprecated_type(types, generic)),
                    NamedReferenceType::Recursive(_) => false,
                }
        }
    }
}

fn fields_name_deprecated_type(types: &Types, fields: &Fields) -> bool {
    match fields {
        Fields::Unit => false,
        Fields::Unnamed(fields) => fields.fields.iter().any(|field| {
            field
                .ty
                .as_ref()
                .is_some_and(|ty| names_deprecated_type(types, ty))
        }),
        Fields::Named(fields) => fields.fields.iter().any(|(_, field)| {
            field
                .ty
                .as_ref()
                .is_some_and(|ty| names_deprecated_type(types, ty))
        }),
    }
}

/// Whether a field's declaration warns because its type names a deprecated
/// type. Nothing warns inside a deprecated declaration, so a deprecated field,
/// or a field of a deprecated type (`in_deprecated`), never does.
fn field_names_deprecated(types: &Types, field: &Field, in_deprecated: bool) -> bool {
    !in_deprecated
        && field.deprecated.is_none()
        && field
            .ty
            .as_ref()
            .is_some_and(|ty| names_deprecated_type(types, ty))
}

/// Whether the generated functions that touch a field must be silenced: the
/// field is deprecated or names a deprecated type.
fn field_needs_silence(types: &Types, field: &Field, in_deprecated: bool) -> bool {
    field.deprecated.is_some() || field_names_deprecated(types, field, in_deprecated)
}

/// Swift warns wherever a deprecated declaration is used, including inside the
/// generated codec of the type that declares it. `@diagnose` (SE-0522, Swift
/// 6.4) silences that inside one function without changing the public API;
/// older compilers skip the attribute and still warn.
fn silence_deprecations(enabled: bool) -> &'static str {
    if enabled {
        "    #if hasAttribute(diagnose)\n    @diagnose(DeprecatedDeclaration, as: ignored)\n    #endif\n"
    } else {
        ""
    }
}

fn fields_deprecated(fields: &Fields) -> bool {
    match fields {
        Fields::Unit => false,
        Fields::Unnamed(fields) => fields.fields.iter().any(|f| f.deprecated.is_some()),
        Fields::Named(fields) => fields.fields.iter().any(|(_, f)| f.deprecated.is_some()),
    }
}

/// Whether an enum's generated codec names a deprecated case, payload field or
/// type. Nothing warns inside a deprecated enum (`in_deprecated`) but its
/// deprecated members, which the codec still names.
fn enum_has_deprecations(types: &Types, e: &Enum, in_deprecated: bool) -> bool {
    e.variants
        .iter()
        .filter(|(_, variant)| !variant.skip)
        .any(|(_, variant)| {
            variant.deprecated.is_some()
                || fields_deprecated(&variant.fields)
                || !in_deprecated && fields_name_deprecated_type(types, &variant.fields)
        })
}

/// A variant's docs, with the docs of its tuple fields folded in as a list:
/// Swift cannot document an associated value on its own.
fn variant_docs(variant: &Variant) -> Cow<'_, str> {
    let Fields::Unnamed(fields) = &variant.fields else {
        return Cow::Borrowed(&variant.docs);
    };
    let items = fields
        .fields
        .iter()
        .enumerate()
        .filter(|(_, field)| field.ty.is_some() && !field.docs.trim().is_empty())
        .map(|(index, field)| {
            let docs = field
                .docs
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            format!("- {index}: {docs}")
        })
        .collect::<Vec<_>>();
    if items.is_empty() {
        return Cow::Borrowed(&variant.docs);
    }
    let mut docs = variant.docs.trim_end().to_string();
    if !docs.is_empty() {
        docs.push_str("\n\n");
    }
    docs.push_str(&items.join("\n"));
    Cow::Owned(docs)
}

fn is_unit_payload(dt: &DataType) -> bool {
    if string_literal_raw_value(dt).is_some() {
        return true;
    }

    let DataType::Enum(enm) = dt else {
        return false;
    };

    let [(_, variant)] = enm.variants.as_slice() else {
        return false;
    };

    match &variant.fields {
        Fields::Unit => true,
        Fields::Unnamed(fields) => fields.fields.is_empty(),
        Fields::Named(fields) => fields.fields.is_empty(),
    }
}

fn enum_payload_to_swift_type(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    variant_name: &str,
    payload: &DataType,
    generic_scope: &[Generic],
) -> Result<String, Error> {
    // An empty payload renders as `Void`/nothing, and a preserved-arity unnamed
    // struct renders as a struct body; neither is a Swift type a `Codable` can
    // carry.
    if payload_renders_empty(payload)
        || matches!(payload, DataType::Struct(strct) if matches!(&strct.fields, Fields::Unnamed(_)))
    {
        return Err(Error::UnsupportedType(format!(
            "variant `{variant_name}` has a payload that Swift's `Codable` cannot encode"
        )));
    }

    Ok(match payload {
        DataType::Tuple(tuple) if tuple.elements.len() > 1 => tuple
            .elements
            .iter()
            .map(|element| datatype_to_swift(swift, format, types, element, generic_scope.to_vec()))
            .collect::<std::result::Result<Vec<_>, _>>()?
            .join(", "),
        _ => datatype_to_swift(swift, format, types, payload, generic_scope.to_vec())?,
    })
}

fn should_emit_variant_wrapper(e: &Enum, variant_name: &str, variant: &Variant) -> bool {
    let Fields::Named(fields) = &variant.fields else {
        return false;
    };

    if fields.fields.is_empty() {
        return false;
    }

    let Some(payload) = serde_variant_payload(e, variant_name, variant) else {
        return true;
    };

    matches!(
        payload,
        DataType::Struct(strct)
            if matches!(
                &strct.fields,
                Fields::Named(named) if !named.fields.is_empty()
            )
    )
}

fn is_unit_like_variant(e: &Enum, variant_name: &str, variant: &Variant) -> bool {
    match &variant.fields {
        Fields::Unit => true,
        Fields::Unnamed(fields) => fields.fields.is_empty() || is_unit_like_newtype(fields),
        Fields::Named(fields) => {
            fields.fields.is_empty()
                || serde_variant_payload(e, variant_name, variant).is_some_and(is_unit_payload)
        }
    }
}

/// Whether the exporter generates a custom `Codable` for this enum instead of
/// leaving it to the compiler.
///
/// This is also exactly the set of enums an unknown-variant case can be added
/// to: an enum with a synthesised `Codable` (`String` raw values, or a plain
/// payload-less enum) has no generated codec to extend and is left alone.
fn enum_needs_custom_codable(format: Option<&dyn Format>, e: &Enum) -> bool {
    // Internal and adjacent tagging put the discriminant in a field, so a
    // synthesised `Codable` would read the wrong shape entirely.
    let has_tagged_variants = e
        .variants
        .iter()
        .any(|(_, variant)| variant_tag(variant).is_some());

    let has_struct_variants = e
        .variants
        .iter()
        .any(|(variant_name, variant)| should_emit_variant_wrapper(e, variant_name, variant));

    // Externally tagged tuple/newtype payloads wrap the payload in a field named
    // after the variant, which only `specta-serde` produces.
    let has_serde_payload_variants = format.is_some()
        && e.variants.iter().any(|(variant_name, variant)| {
            serde_variant_payload(e, variant_name, variant)
                .is_some_and(|_| !is_unit_like_variant(e, variant_name, variant))
        });

    is_untagged(e) || has_tagged_variants || has_struct_variants || has_serde_payload_variants
}

/// Whether the enum gains a catch-all case for variants this build does not
/// know. An untagged enum has no tag to keep, so it never does.
fn enum_has_unknown_case(swift: &Swift, format: Option<&dyn Format>, e: &Enum) -> bool {
    swift.unknown_variants && !is_untagged(e) && enum_needs_custom_codable(format, e)
}

/// The `content` key of an adjacently tagged enum, recovered from the variants
/// whose payload is nested under it. `None` means every variant merges its
/// payload into the tag (internally tagged), so an unknown payload is the
/// remaining fields rather than a single `content` value.
fn adjacent_content_key(e: &Enum) -> Option<&str> {
    e.variants.iter().find_map(|(_, variant)| {
        if variant.skip {
            return None;
        }
        let tag = variant_tag(variant)?;
        tagged_payload(variant, tag.key).content_key
    })
}

/// The Swift case name for an enum's catch-all unknown variant.
///
/// `unknown` is the natural name, but a build may already have a variant that
/// converts to it, so fall back to an unambiguous alternative rather than
/// emitting a duplicate case.
fn unknown_case_name(swift: &Swift, e: &Enum) -> String {
    let taken = |name: &str| {
        e.variants.iter().any(|(variant_name, variant)| {
            !variant.skip && swift.naming.convert_enum_case(variant_name.as_ref()) == name
        })
    };

    let mut index = 0;
    loop {
        let candidate = match index {
            0 => "unknown".to_string(),
            1 => "unknownVariant".to_string(),
            n => format!("unknownVariant{n}"),
        };
        if !taken(&candidate) {
            return candidate;
        }
        index += 1;
    }
}

/// Whether any exported enum will gain an `unknown` case, and so needs the
/// `JSONValue` helper injected alongside it.
pub fn needs_json_value(swift: &Swift, format: Option<&dyn Format>, types: &Types) -> bool {
    types.into_sorted_iter().any(
        |ndt| matches!(&ndt.ty, Some(DataType::Enum(e)) if enum_has_unknown_case(swift, format, e)),
    )
}

/// Export a single type to Swift.
pub fn export_type(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    ndt: &specta::datatype::NamedDataType,
) -> Result<String, Error> {
    // A named tuple definition (e.g. produced by specta-serde when
    // `#[serde(skip)]` reduces a tuple struct to one live field) renders
    // exactly like a tuple struct with the same elements.
    let tuple_as_struct = match &ndt.ty {
        Some(DataType::Tuple(tuple)) => {
            let mut builder = Struct::unnamed();
            for element in &tuple.elements {
                builder = builder.field(Field::new(element.clone()));
            }
            Some(builder.build())
        }
        _ => None,
    };
    let ndt_ty = tuple_as_struct.as_ref().or(ndt.ty.as_ref());

    if !matches!(ndt_ty, Some(DataType::Struct(_) | DataType::Enum(_))) {
        return Ok(String::new());
    }
    let mut result = String::new();

    let mut deprecation = String::new();
    push_deprecated(
        &mut deprecation,
        "",
        ndt.deprecated.as_ref(),
        "This type is deprecated",
    );
    push_docs(&mut result, "", &ndt.docs);
    result.push_str(&deprecation);

    let generic_scope = ndt
        .generics
        .iter()
        .map(|generic| generic.reference())
        .collect::<Vec<_>>();

    let name = swift.naming.convert(&ndt.name);
    let (generics, generic_where) = generic_parameters(swift, &ndt.generics);
    let sendable = sendable_conformance(&ndt.generics);

    // Format based on type
    match ndt_ty.expect("checked above") {
        DataType::Struct(s) => {
            // serde only key-encodes named fields; a newtype writes its bare
            // value and a tuple struct writes an array, so those shapes need a
            // custom `Codable` rather than the synthesised keyed one.
            let shape = struct_wire_shape(s, tuple_as_struct.is_some());
            let body = match &shape {
                StructWireShape::Keyed => {
                    struct_to_swift(swift, format, types, s, generic_scope.clone(), Some(ndt))?
                }
                StructWireShape::Unit => unit_struct_body(&name),
                StructWireShape::Newtype(field) => newtype_struct_body(
                    swift,
                    format,
                    types,
                    ndt,
                    &name,
                    field,
                    generic_scope.clone(),
                )?,
                StructWireShape::Sequence(fields) => sequence_struct_body(
                    swift,
                    format,
                    types,
                    ndt,
                    &name,
                    fields,
                    generic_scope.clone(),
                )?,
            };

            let mut protocols = vec!["Codable"];
            protocols.extend(sendable);
            result.push_str(&format!(
                "public struct {}{}: {}{} {{\n",
                name,
                generics,
                swift.conformance_list(&protocols),
                generic_where
            ));
            result.push_str(&body);
            result.push('}');
        }
        DataType::Enum(e) => {
            let formatted_enum =
                match apply_datatype_format(None, types, ndt_ty.expect("checked above"))? {
                    DataType::Enum(e) => Some(e),
                    _ => None,
                };
            let e = formatted_enum
                .as_ref()
                .filter(|e| resolved_string_enum(e).is_some())
                .unwrap_or(e);

            // A Rust enum with no variants is uninhabited, and Swift rejects the
            // shape this used to emit for one: an empty case list cannot declare
            // a raw type or synthesise `Codable`. An empty enum is still the
            // faithful shape - it is what makes the compiler treat the type as
            // uninhabited - so declare it plainly and write the `Codable`
            // conformance by hand.
            //
            // Swift then knows no value can exist, so it reports generated code
            // that runs after one as "will never be executed". That diagnostic is
            // correct, and intended: the type genuinely has no values.
            // See <https://github.com/specta-rs/specta/issues/625>.
            if e.variants.iter().all(|(_, variant)| variant.skip) {
                let mut protocols = Vec::new();
                protocols.extend(sendable);
                result.push_str(&format!(
                    "public enum {}{}{}{} {{\n",
                    name,
                    generics,
                    if protocols.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", swift.conformance_list(&protocols))
                    },
                    generic_where
                ));
                result.push('}');
                result.push_str(&uninhabited_enum_codable(&name));
                result.push_str(&sendable_conditional_conformance(&name, &ndt.generics));
                return Ok(deprecate_extensions(result, &deprecation));
            }

            // Internal and adjacent tagging put the discriminant in a field, so
            // a synthesised `Codable` would read the wrong shape entirely.
            let has_tagged_variants = e
                .variants
                .iter()
                .any(|(_, variant)| variant_tag(variant).is_some());

            // A tagged enum's variants are string literals only because the tag
            // is one; a `String` raw type would advertise raw values that do not
            // match the wire tag.
            let is_string_enum_val = !has_tagged_variants && resolved_string_enum(e).is_some();

            let needs_custom_codable = enum_needs_custom_codable(format, e);

            // Determine protocols based on whether we'll generate custom Codable
            let mut protocols = Vec::new();
            if is_string_enum_val {
                // A custom `Codable` is generated as an extension, so listing it
                // here would declare the conformance twice.
                protocols.push("String");
                if !needs_custom_codable {
                    protocols.push("Codable");
                }
            } else if !needs_custom_codable {
                protocols.push("Codable");
            }
            protocols.extend(sendable);

            let protocols = swift.conformance_list(&protocols);
            let protocol_part = if protocols.is_empty() {
                String::new()
            } else {
                format!(": {protocols}")
            };

            result.push_str(&format!(
                "public enum {}{}{}{} {{\n",
                name, generics, protocol_part, generic_where
            ));
            let mut enum_body =
                enum_to_swift(swift, format, types, e, generic_scope.clone(), Some(ndt))?;
            // The catch-all only makes sense where a custom `Codable` reads the
            // tag; an enum Swift decodes by synthesis has no codec to extend.
            if enum_has_unknown_case(swift, format, e) {
                let case = unknown_case_name(swift, e);
                enum_body.push_str(&format!(
                    "    case {}(tag: String, content: JSONValue?)\n",
                    case
                ));
            }
            result.push_str(&enum_body);
            result.push('}');

            // Generate struct definitions for named field variants
            let struct_definitions = generate_enum_structs(
                swift,
                format,
                types,
                e,
                generic_scope.clone(),
                &ndt.generics,
                &name,
                &deprecation,
            )?;
            result.push_str(&struct_definitions);

            // Generate custom Codable implementation for enums with struct variants
            if needs_custom_codable {
                let codable_impl = generate_enum_codable_impl(
                    swift,
                    format,
                    types,
                    e,
                    generic_scope.clone(),
                    &name,
                    silence_deprecations(enum_has_deprecations(types, e, ndt.deprecated.is_some())),
                )?;
                result.push_str(&codable_impl);
            }
        }
        _ => {
            return Ok(String::new());
        }
    }

    // A generic type cannot declare `Sendable` directly, because its stored
    // values are the generic parameters, so the conformance is conditional.
    result.push_str(&sendable_conditional_conformance(&name, &ndt.generics));

    Ok(deprecate_extensions(result, &deprecation))
}

/// Naming a deprecated type warns even in its own extensions, unless the
/// extension is deprecated too, so each one repeats the type's `@available`.
/// Every extension in a declaration's output extends the type or one of its
/// variant wrapper structs, which are deprecated along with it.
fn deprecate_extensions(declaration: String, deprecation: &str) -> String {
    if deprecation.is_empty() {
        return declaration;
    }
    declaration.replace("\nextension ", &format!("\n{deprecation}extension "))
}

/// The `Sendable` conformance a generated type declaration should carry.
///
/// Everything the exporter emits is a value type built from `Sendable` parts, so
/// the conformance is checked by the compiler rather than written as
/// `@unchecked Sendable`. A generic type leaves this out and gets a conditional
/// conformance instead (see [`sendable_conditional_conformance`]).
fn sendable_conformance(generics: &[GenericDefinition]) -> Option<&'static str> {
    generics.is_empty().then_some("Sendable")
}

/// Render the generic parameters of a generated declaration, plus the `where`
/// clause some styles put the bound in.
///
/// The declaration conforms to `Codable` itself, so each parameter has to
/// conform too: Swift rejects that conformance when a stored value is an
/// unconstrained generic parameter. The configured protocols are part of the
/// bound for the same reason.
fn generic_parameters(swift: &Swift, generics: &[GenericDefinition]) -> (String, String) {
    if generics.is_empty() {
        return (String::new(), String::new());
    }

    let bound = swift.generic_bound();
    let names = generics
        .iter()
        .map(|generic| generic.name.to_string())
        .collect::<Vec<_>>();

    match swift.generics {
        GenericStyle::Protocol => (
            format!(
                "<{}>",
                names
                    .iter()
                    .map(|name| format!("{name}: {bound}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            String::new(),
        ),
        GenericStyle::Typealias => (
            format!("<{}>", names.join(", ")),
            format!(
                " where {}",
                names
                    .iter()
                    .map(|name| format!("{name}: {bound}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
    }
}

/// The generic arguments a use site passes for a set of parameters (`<T, E>`).
fn generic_arguments(generics: &[Generic]) -> String {
    if generics.is_empty() {
        return String::new();
    }

    format!(
        "<{}>",
        generics
            .iter()
            .map(|generic| generic.name().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// The conditional `Sendable` conformance a generic type needs.
///
/// A generic type is only `Sendable` when each of its parameters is, and a
/// declaration cannot express that, so the conformance goes in an extension:
/// `extension Response: Sendable where T: Sendable`.
fn sendable_conditional_conformance(name: &str, generics: &[GenericDefinition]) -> String {
    if generics.is_empty() {
        return String::new();
    }

    let constraints = generics
        .iter()
        .map(|generic| format!("{}: Sendable", generic.name))
        .collect::<Vec<_>>()
        .join(", ");

    format!("\n\nextension {name}: Sendable where {constraints} {{}}")
}

/// Convert a DataType to Swift syntax.
pub fn datatype_to_swift(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    dt: &DataType,
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    let dt = apply_datatype_format(format, types, dt)?;

    match &dt {
        DataType::Primitive(p) => primitive_to_swift(p),
        // DataType::Literal(l) => literal_to_swift(l),
        DataType::List(l) => list_to_swift(swift, format, types, l, generic_scope.clone()),
        DataType::Map(m) => map_to_swift(swift, format, types, m, generic_scope.clone()),
        DataType::Nullable(def) => {
            let inner = datatype_to_swift(swift, format, types, def, generic_scope)?;
            Ok(match swift.optionals {
                crate::swift::OptionalStyle::QuestionMark => format!("{}?", inner),
                crate::swift::OptionalStyle::Optional => format!("Optional<{}>", inner),
            })
        }
        DataType::Struct(s) => {
            // Check if this is a Duration struct by looking at its fields
            if is_duration_struct(s) {
                return Ok("RustDuration".to_string());
            }
            struct_to_swift(swift, format, types, s, generic_scope, None)
        }
        DataType::Enum(e) => enum_to_swift(swift, format, types, e, generic_scope, None),
        DataType::Tuple(t) => tuple_to_swift(swift, format, types, t, generic_scope.clone()),
        DataType::Reference(r) => reference_to_swift(swift, format, types, r, &generic_scope),
        DataType::Generic(g) => generic_to_swift(g, &generic_scope),
        DataType::Intersection(_) => Err(Error::UnsupportedType(
            "Intersection types are not supported by the Swift exporter; this usually comes from \
             an internally tagged variant whose payload is merged into the tag, which Swift's \
             `Codable` cannot express"
                .to_string(),
        )),
    }
}

fn apply_datatype_format(
    format: Option<&dyn Format>,
    types: &Types,
    dt: &DataType,
) -> Result<DataType, Error> {
    if contains_generic_reference(dt) {
        let Some(format) = format else {
            return apply_datatype_format_children(None, types, dt.clone());
        };

        match format.map_type(types, dt) {
            Ok(std::borrow::Cow::Borrowed(dt)) => {
                return apply_datatype_format_children(Some(format), types, dt.clone());
            }
            Ok(std::borrow::Cow::Owned(dt)) => {
                return apply_datatype_format_children(Some(format), types, dt);
            }
            Err(err) if err.to_string().contains("Unresolved generic reference") => {
                return apply_datatype_format_children(Some(format), types, dt.clone());
            }
            Err(err) => return Err(Error::format("datatype formatter failed", err)),
        }
    }

    if contains_recursive_reference(dt) {
        return apply_datatype_format_children(format, types, dt.clone());
    }

    let Some(format) = format else {
        return apply_datatype_format_children(None, types, dt.clone());
    };

    let mapped = format
        .map_type(types, dt)
        .map_err(|err| Error::format("datatype formatter failed", err))?;

    match mapped {
        std::borrow::Cow::Borrowed(dt) => {
            apply_datatype_format_children(Some(format), types, dt.clone())
        }
        std::borrow::Cow::Owned(dt) => apply_datatype_format_children(Some(format), types, dt),
    }
}

fn apply_datatype_format_children(
    format: Option<&dyn Format>,
    types: &Types,
    mut dt: DataType,
) -> Result<DataType, Error> {
    match &mut dt {
        DataType::Primitive(_) => {}
        DataType::List(list) => {
            *list.ty = apply_datatype_format(format, types, &list.ty)?;
        }
        DataType::Map(map) => {
            let key = apply_datatype_format(format, types, map.key_ty())?;
            let value = apply_datatype_format(format, types, map.value_ty())?;
            map.set_key_ty(key);
            map.set_value_ty(value);
        }
        DataType::Nullable(inner) => {
            **inner = apply_datatype_format(format, types, inner)?;
        }
        DataType::Struct(strct) => map_fields(format, types, &mut strct.fields)?,
        DataType::Enum(enm) => {
            for (_, variant) in &mut enm.variants {
                map_fields(format, types, &mut variant.fields)?;
            }
        }
        DataType::Tuple(tuple) => {
            for element in &mut tuple.elements {
                *element = apply_datatype_format(format, types, element)?;
            }
        }
        DataType::Intersection(intersection) => {
            for element in intersection {
                *element = apply_datatype_format(format, types, element)?;
            }
        }
        DataType::Reference(Reference::Named(reference)) => match &mut reference.inner {
            specta::datatype::NamedReferenceType::Reference { generics, .. } => {
                for (_, generic) in generics {
                    *generic = apply_datatype_format(format, types, generic)?;
                }
            }
            specta::datatype::NamedReferenceType::Inline { .. }
            | specta::datatype::NamedReferenceType::Recursive(_) => {}
        },
        DataType::Reference(Reference::Opaque(_)) | DataType::Generic(_) => {}
    }

    Ok(dt)
}

fn map_fields(
    format: Option<&dyn Format>,
    types: &Types,
    fields: &mut Fields,
) -> Result<(), Error> {
    match fields {
        Fields::Unit => {}
        Fields::Unnamed(unnamed) => {
            for field in &mut unnamed.fields {
                if let Some(ty) = field.ty.as_mut() {
                    *ty = apply_datatype_format(format, types, ty)?;
                }
            }
        }
        Fields::Named(named) => {
            for (_, field) in &mut named.fields {
                if let Some(ty) = field.ty.as_mut() {
                    *ty = apply_datatype_format(format, types, ty)?;
                }
            }
        }
    }

    Ok(())
}

fn contains_generic_reference(dt: &DataType) -> bool {
    match dt {
        DataType::Primitive(_) => false,
        DataType::List(list) => contains_generic_reference(&list.ty),
        DataType::Map(map) => {
            contains_generic_reference(map.key_ty()) || contains_generic_reference(map.value_ty())
        }
        DataType::Nullable(inner) => contains_generic_reference(inner),
        DataType::Struct(strct) => fields_contain_generic_reference(&strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter()
            .any(|(_, variant)| fields_contain_generic_reference(&variant.fields)),
        DataType::Tuple(tuple) => tuple.elements.iter().any(contains_generic_reference),
        DataType::Reference(Reference::Named(reference)) => match &reference.inner {
            NamedReferenceType::Reference { generics, .. } => generics
                .iter()
                .any(|(_, generic)| contains_generic_reference(generic)),
            NamedReferenceType::Inline { .. } | NamedReferenceType::Recursive(_) => false,
        },
        DataType::Reference(Reference::Opaque(_)) => false,
        DataType::Generic(_) => true,
        DataType::Intersection(types) => types.iter().any(contains_generic_reference),
    }
}

fn fields_contain_generic_reference(fields: &Fields) -> bool {
    match fields {
        Fields::Unit => false,
        Fields::Unnamed(unnamed) => unnamed
            .fields
            .iter()
            .any(|field| field.ty.as_ref().is_some_and(contains_generic_reference)),
        Fields::Named(named) => named
            .fields
            .iter()
            .any(|(_, field)| field.ty.as_ref().is_some_and(contains_generic_reference)),
    }
}

/// Searches whether a value stores a `target` inline, directly or through the
/// named types it holds. Swift rejects such a value type unless something on
/// the cycle is `indirect`.
///
/// Arrays and dictionaries keep their elements on the heap, so they end the
/// search. A generic argument is assumed to be stored. `target` must be borrowed
/// from `types`, as named types are compared by address.
struct InlineSearch<'a> {
    types: &'a Types,
    target: &'a NamedDataType,
    /// Whether to search through named enums. Every cycle through one is
    /// already broken by that enum's `indirect` case.
    through_enums: bool,
    visited: Vec<&'a NamedDataType>,
}

impl<'a> InlineSearch<'a> {
    /// Whether the associated value of a case of the enum `target` contains
    /// `target`, so the case must be `indirect`.
    fn case_is_indirect(types: &'a Types, target: &'a NamedDataType, fields: &'a Fields) -> bool {
        Self {
            types,
            target,
            through_enums: true,
            visited: Vec::new(),
        }
        .fields(fields)
    }

    /// Whether a stored property of the struct `target` contains `target`
    /// through structs alone, so it must be stored behind `@Indirect`.
    fn property_is_indirect(types: &'a Types, target: &'a NamedDataType, field: &'a Field) -> bool {
        let mut search = Self {
            types,
            target,
            through_enums: false,
            visited: Vec::new(),
        };
        field.ty.as_ref().is_some_and(|ty| search.ty(ty))
    }

    fn fields(&mut self, fields: &'a Fields) -> bool {
        match fields {
            Fields::Unit => false,
            Fields::Unnamed(unnamed) => unnamed.fields.iter().any(|field| self.field(field)),
            Fields::Named(named) => named.fields.iter().any(|(_, field)| self.field(field)),
        }
    }

    fn field(&mut self, field: &'a Field) -> bool {
        field.ty.as_ref().is_some_and(|ty| self.ty(ty))
    }

    fn ty(&mut self, ty: &'a DataType) -> bool {
        match ty {
            DataType::Primitive(_)
            | DataType::Generic(_)
            | DataType::List(_)
            | DataType::Map(_)
            | DataType::Reference(Reference::Opaque(_)) => false,
            DataType::Nullable(inner) => self.ty(inner),
            DataType::Struct(strct) => self.fields(&strct.fields),
            DataType::Enum(enm) => enm
                .variants
                .iter()
                .any(|(_, variant)| self.fields(&variant.fields)),
            DataType::Tuple(tuple) => tuple.elements.iter().any(|element| self.ty(element)),
            DataType::Intersection(elements) => elements.iter().any(|element| self.ty(element)),
            DataType::Reference(Reference::Named(reference)) => {
                let Some(ndt) = self.types.get(reference) else {
                    return false;
                };
                if std::ptr::eq(ndt, self.target) {
                    return true;
                }
                // `reference_to_swift` renders `Vec` as an array.
                if ndt.name == "Vec"
                    || (!self.through_enums && matches!(ndt.ty, Some(DataType::Enum(_))))
                    || self.visited.iter().any(|seen| std::ptr::eq(*seen, ndt))
                {
                    return false;
                }
                self.visited.push(ndt);
                let stored = match &reference.inner {
                    NamedReferenceType::Inline { dt, .. } => return self.ty(dt),
                    NamedReferenceType::Reference { generics, .. } => generics.as_slice(),
                    NamedReferenceType::Recursive(_) => &[],
                };
                stored.iter().any(|(_, generic)| self.ty(generic))
                    || ndt.ty.as_ref().is_some_and(|ty| self.ty(ty))
            }
        }
    }
}

fn contains_recursive_reference(dt: &DataType) -> bool {
    match dt {
        DataType::Primitive(_)
        | DataType::Generic(_)
        | DataType::Reference(Reference::Opaque(_)) => false,
        DataType::List(list) => contains_recursive_reference(&list.ty),
        DataType::Map(map) => {
            contains_recursive_reference(map.key_ty())
                || contains_recursive_reference(map.value_ty())
        }
        DataType::Nullable(inner) => contains_recursive_reference(inner),
        DataType::Struct(strct) => fields_contain_recursive_reference(&strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter()
            .any(|(_, variant)| fields_contain_recursive_reference(&variant.fields)),
        DataType::Tuple(tuple) => tuple.elements.iter().any(contains_recursive_reference),
        DataType::Reference(Reference::Named(reference)) => match &reference.inner {
            NamedReferenceType::Recursive(_) => true,
            NamedReferenceType::Reference { generics, .. } => generics
                .iter()
                .any(|(_, generic)| contains_recursive_reference(generic)),
            NamedReferenceType::Inline { .. } => false,
        },
        DataType::Intersection(types) => types.iter().any(contains_recursive_reference),
    }
}

fn fields_contain_recursive_reference(fields: &Fields) -> bool {
    match fields {
        Fields::Unit => false,
        Fields::Unnamed(unnamed) => unnamed
            .fields
            .iter()
            .any(|field| field.ty.as_ref().is_some_and(contains_recursive_reference)),
        Fields::Named(named) => named
            .fields
            .iter()
            .any(|(_, field)| field.ty.as_ref().is_some_and(contains_recursive_reference)),
    }
}

/// Check if a struct is a Duration by examining its fields
pub fn is_duration_struct(s: &specta::datatype::Struct) -> bool {
    match &s.fields {
        specta::datatype::Fields::Named(fields) => {
            let field_names: Vec<String> = fields
                .fields
                .iter()
                .map(|(name, _)| name.to_string())
                .collect();
            // Duration has exactly two fields: "secs" (u64) and "nanos" (u32)
            field_names.len() == 2
                && field_names.contains(&"secs".to_string())
                && field_names.contains(&"nanos".to_string())
        }
        _ => false,
    }
}

/// Convert primitive types to Swift.
fn primitive_to_swift(primitive: &Primitive) -> Result<String, Error> {
    Ok(match primitive {
        Primitive::i8 => "Int8".to_string(),
        Primitive::i16 => "Int16".to_string(),
        Primitive::i32 => "Int32".to_string(),
        Primitive::i64 => "Int64".to_string(),
        Primitive::isize => "Int".to_string(),
        Primitive::u8 => "UInt8".to_string(),
        Primitive::u16 => "UInt16".to_string(),
        Primitive::u32 => "UInt32".to_string(),
        Primitive::u64 => "UInt64".to_string(),
        Primitive::usize => "UInt".to_string(),
        Primitive::f32 => "Float".to_string(),
        Primitive::f64 => "Double".to_string(),
        Primitive::bool => "Bool".to_string(),
        Primitive::char => "Character".to_string(),
        Primitive::str => "String".to_string(),
        Primitive::i128 | Primitive::u128 => {
            return Err(Error::UnsupportedType(
                "Swift does not support 128-bit integers".to_string(),
            ));
        }
        Primitive::f16 => {
            return Err(Error::UnsupportedType(
                "Swift does not support f16".to_string(),
            ));
        }
        Primitive::f128 => {
            return Err(Error::UnsupportedType(
                "Swift does not support f128".to_string(),
            ));
        }
    })
}

// /// Convert literal types to Swift.
// fn literal_to_swift(literal: &specta::datatype::Literal) -> Result<String, Error> {
//     Ok(match literal {
//         specta::datatype::Literal::i8(v) => v.to_string(),
//         specta::datatype::Literal::i16(v) => v.to_string(),
//         specta::datatype::Literal::i32(v) => v.to_string(),
//         specta::datatype::Literal::u8(v) => v.to_string(),
//         specta::datatype::Literal::u16(v) => v.to_string(),
//         specta::datatype::Literal::u32(v) => v.to_string(),
//         specta::datatype::Literal::f32(v) => v.to_string(),
//         specta::datatype::Literal::f64(v) => v.to_string(),
//         specta::datatype::Literal::bool(v) => v.to_string(),
//         specta::datatype::Literal::String(s) => format!("\"{}\"", s),
//         specta::datatype::Literal::char(c) => format!("\"{}\"", c),
//         specta::datatype::Literal::None => "nil".to_string(),
//         _ => {
//             return Err(Error::UnsupportedType(
//                 "Unsupported literal type".to_string(),
//             ));
//         }
//     })
// }

/// Convert list types to Swift arrays.
fn list_to_swift(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    list: &specta::datatype::List,
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    let element_type = datatype_to_swift(swift, format, types, &list.ty, generic_scope)?;
    Ok(format!("[{}]", element_type))
}

/// Convert map types to Swift dictionaries.
fn map_to_swift(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    map: &specta::datatype::Map,
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    let key_type = datatype_to_swift(swift, format, types, map.key_ty(), generic_scope.clone())?;
    let value_type = datatype_to_swift(swift, format, types, map.value_ty(), generic_scope)?;
    Ok(format!("[{}: {}]", key_type, value_type))
}

/// Convert struct types to Swift.
fn struct_to_swift(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    s: &specta::datatype::Struct,
    generic_scope: Vec<Generic>,
    owner: Option<&NamedDataType>,
) -> Result<String, Error> {
    match &s.fields {
        specta::datatype::Fields::Unit => Ok("Void".to_string()),
        specta::datatype::Fields::Unnamed(fields) => {
            if fields.fields.is_empty() {
                Ok("Void".to_string())
            } else if fields.fields.len() == 1 {
                // Single field tuple struct - convert to a proper struct with a 'value' field
                let Some(ty) = fields.fields[0].ty.as_ref() else {
                    // The sole field is skipped (`ty: None`), so nothing
                    // reaches the wire.
                    return Ok("Void".to_string());
                };
                let field_type = datatype_to_swift(swift, format, types, ty, generic_scope)?;
                Ok(format!("    let value: {}\n", field_type))
            } else {
                // Multiple field tuple struct - convert to a proper struct with numbered fields
                let mut result = String::new();
                for (i, field) in fields.fields.iter().enumerate() {
                    // Skipped slots (`ty: None` markers preserving the
                    // declared arity) never reach the wire.
                    let Some(ty) = field.ty.as_ref() else {
                        continue;
                    };
                    let field_type =
                        datatype_to_swift(swift, format, types, ty, generic_scope.clone())?;
                    // A `#[serde(default)]` trailing tuple element may be
                    // absent on deserialize; Swift's closest representation
                    // is an Optional property.
                    let optional_marker = optional_suffix(field, ty);
                    push_field_metadata(&mut result, field, false);
                    result.push_str(&format!(
                        "    public let field{}: {}{}\n",
                        i, field_type, optional_marker
                    ));
                }
                Ok(result)
            }
        }
        specta::datatype::Fields::Named(fields) => {
            let container_default = s.attributes.contains_key("serde:container:default");
            let live = keyed_fields(
                swift,
                format,
                types,
                fields,
                container_default,
                &generic_scope,
            )?;

            // An empty named struct writes `{}` and reads `{}`, which the
            // synthesised keyed `Codable` already produces exactly. Only the
            // public initializer is added so it stays constructible from
            // another module, like every other named struct.
            if live.is_empty() {
                return Ok("    public init() {}\n".to_string());
            }

            let in_deprecated = owner.is_some_and(|owner| owner.deprecated.is_some());
            let mut result = String::new();
            for field in &live {
                push_field_metadata(
                    &mut result,
                    field.field,
                    field_names_deprecated(types, field.field, in_deprecated),
                );
                result.push_str(&format!(
                    "    {} {}: {}\n",
                    property_declaration(types, owner, field.field),
                    field.property,
                    field.property_type
                ));
            }
            let silence = silence_deprecations(
                live.iter()
                    .any(|field| field_needs_silence(types, field.field, in_deprecated)),
            );

            // A hand-written codec needs its `CodingKeys` spelled out: the
            // compiler only synthesises them alongside a synthesised codec.
            result.push_str("\n    private enum CodingKeys: String, CodingKey {\n");
            for field in &live {
                result.push_str(&format!(
                    "        case {} = {}\n",
                    field.property,
                    swift_string_literal(field.wire_key)
                ));
            }
            result.push_str("    }\n");

            // The synthesised memberwise initializer is internal, so a public
            // struct needs an explicit `public init`.
            let parameters = live
                .iter()
                .map(|field| format!("{}: {}", field.property, field.property_type))
                .collect::<Vec<_>>()
                .join(", ");
            let assignments = live
                .iter()
                .map(|field| format!("        self.{} = {}", field.property, field.property))
                .collect::<Vec<_>>()
                .join("\n");
            result.push_str(&format!(
                "\n{silence}    public init({parameters}) {{\n{assignments}\n    }}\n"
            ));

            // serde accepts an absent key only for an `Option<T>` or a
            // `#[serde(default)]` field (see `may_be_absent_on_decode`); every
            // other field, including one with a bare `skip_serializing_if`, is
            // required.
            result.push_str(&format!(
                "\n{silence}    public init(from decoder: Decoder) throws {{\n"
            ));
            result.push_str(
                "        let container = try decoder.container(keyedBy: CodingKeys.self)\n",
            );
            for field in &live {
                let call = if field.may_be_absent_on_decode() {
                    "decodeIfPresent"
                } else {
                    "decode"
                };
                result.push_str(&format!(
                    "        self.{} = try container.{call}({}.self, forKey: .{})\n",
                    field.property, field.decode_type, field.property
                ));
            }
            result.push_str("    }\n");

            // serde writes every field -- a plain `Option<T>` and a
            // `#[serde(default)] Option<T>` are written as `null` -- and omits
            // only a `skip_serializing_if` field. A defaulted non-`Option`
            // field is also omitted when nil, because Swift cannot know the
            // Rust default that serde would otherwise write.
            result.push_str(&format!(
                "\n{silence}    public func encode(to encoder: Encoder) throws {{\n"
            ));
            result
                .push_str("        var container = encoder.container(keyedBy: CodingKeys.self)\n");
            for field in &live {
                if field.may_be_absent() {
                    result.push_str(&format!(
                        "        if let {} = {} {{\n            try container.encode({}, forKey: .{})\n        }}\n",
                        field.property, field.property, field.property, field.property
                    ));
                } else {
                    result.push_str(&format!(
                        "        try container.encode({}, forKey: .{})\n",
                        field.property, field.property
                    ));
                }
            }
            result.push_str("    }\n");

            Ok(result)
        }
    }
}

/// How a struct declares a stored property. One that contains its own struct
/// is stored behind the generated `@Indirect` wrapper, as a Swift value type
/// cannot contain itself.
fn property_declaration(
    types: &Types,
    owner: Option<&NamedDataType>,
    field: &Field,
) -> &'static str {
    match owner {
        Some(owner) if InlineSearch::property_is_indirect(types, owner, field) => {
            "@Indirect public private(set) var"
        }
        _ => "public let",
    }
}

/// Whether any exported struct stores a property behind `@Indirect`, and so
/// needs the helper injected alongside it.
pub fn needs_indirect(types: &Types) -> bool {
    types.into_sorted_iter().any(|ndt| {
        let fields = match &ndt.ty {
            Some(DataType::Struct(strct)) => &strct.fields,
            _ => return false,
        };
        let mut fields: Box<dyn Iterator<Item = &Field>> = match fields {
            Fields::Unit => return false,
            Fields::Unnamed(unnamed) => Box::new(unnamed.fields.iter()),
            Fields::Named(named) => Box::new(named.fields.iter().map(|(_, field)| field)),
        };
        fields.any(|field| InlineSearch::property_is_indirect(types, ndt, field))
    })
}

/// A live named field of a keyed struct, with the names and types its generated
/// `Codable` needs.
struct KeyedField<'a> {
    /// The generated Swift property name (`convert_field`, keyword-escaped).
    property: String,
    /// The wire key serde uses, which the `CodingKeys` case maps to.
    wire_key: &'a str,
    /// The declared field, which carries the optionality flags.
    field: &'a Field,
    /// The rendered Swift property type, including any `?`.
    property_type: String,
    /// The rendered type handed to `decode`/`decodeIfPresent`: the field's
    /// `Nullable` is unwrapped so a single `?` from `decodeIfPresent` yields
    /// the property's optionality.
    decode_type: String,
    /// Whether serde tolerates an absent key for this field on its own: it
    /// carries `#[serde(default)]`, or its struct does.
    defaulted: bool,
}

impl KeyedField<'_> {
    /// Whether serde may omit the key when encoding.
    ///
    /// `#[serde(skip_serializing_if = ...)]` omits the field when it is nil. A
    /// defaulted non-`Option` field is also omittable: Swift cannot know the
    /// Rust default, so a nil value is only representable by dropping the key.
    /// An `Option` (including one hidden behind a `#[specta(type = ...)]`
    /// override) is *not* omittable -- serde writes it as `null`.
    fn may_be_absent(&self) -> bool {
        field_may_be_absent(self.field)
    }

    /// Whether serde accepts an absent key when decoding, as opposed to
    /// requiring it. See [`field_may_be_absent_on_decode`].
    fn may_be_absent_on_decode(&self) -> bool {
        field_may_be_absent_on_decode(self.field, self.defaulted)
    }
}

/// The `?` a keyed field's generated property needs.
///
/// A `Nullable` datatype renders as `T?` on its own. A `#[specta(type = ...)]`
/// override can hide a declared `Option<T>` behind a non-nullable datatype, but
/// serde still treats the field as an `Option` (writing `null` and tolerating
/// an absent key), so the property must be optional to represent that.
fn keyed_optional_suffix(field: &Field, ty: &DataType, rust_nullable: bool) -> &'static str {
    if (field.optional || rust_nullable) && !matches!(ty, DataType::Nullable(_)) {
        "?"
    } else {
        ""
    }
}

/// The live named fields of a keyed struct, in declaration order.
fn keyed_fields<'a>(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    fields: &'a NamedFields,
    container_default: bool,
    generic_scope: &[Generic],
) -> Result<Vec<KeyedField<'a>>, Error> {
    let mut out = Vec::new();
    for (name, field) in &fields.fields {
        // A skipped field (`ty: None`) never reaches the wire.
        let Some(original) = field.ty.as_ref() else {
            continue;
        };
        if unsupported_payload_field(field) {
            return Err(Error::UnsupportedType(format!(
                "field {name:?} of a named struct has a type Swift's `Codable` cannot encode"
            )));
        }
        let rust_nullable = field.attributes.contains_key("specta:nullable");
        let property_type = format!(
            "{}{}",
            datatype_to_swift(swift, format, types, original, generic_scope.to_vec())?,
            keyed_optional_suffix(field, original, rust_nullable)
        );
        let decode_type = datatype_to_swift(
            swift,
            format,
            types,
            field_decode_type(field).expect("a live field has a decode type"),
            generic_scope.to_vec(),
        )?;
        out.push(KeyedField {
            property: swift.naming.convert_field(name.as_ref()),
            wire_key: name.as_ref(),
            field,
            property_type,
            decode_type,
            defaulted: container_default || field.attributes.contains_key("serde:field:default"),
        });
    }
    Ok(out)
}

/// The serde wire shape of a named struct, which decides which `Codable`
/// container the generated Swift has to use.
///
/// serde only key-encodes structs with named fields. A newtype struct writes its
/// bare inner value and a tuple struct writes a JSON array, so relying on the
/// synthesised keyed `Codable` cannot round-trip either shape
/// (<https://github.com/specta-rs/specta/issues/596>).
enum StructWireShape<'a> {
    /// A named-field struct: serde key-encodes every field (a `nil` `Option<T>`
    /// is written as `null`, not omitted), so the codec is written by hand
    /// rather than left to the synthesised one, which uses `encodeIfPresent`.
    Keyed,
    /// A unit struct: serde writes `null`.
    Unit,
    /// A genuine newtype struct (declared arity 1): serde writes the bare inner
    /// value, so the codec needs a single-value container.
    Newtype(&'a Field),
    /// A tuple struct, or a named `DataType::Tuple` definition: serde writes a
    /// JSON array, so the codec needs an unkeyed container. Each declared field
    /// keeps its position so a skipped slot does not renumber the live elements.
    Sequence(Vec<(usize, &'a Field)>),
}

fn struct_wire_shape<'a>(strct: &'a Struct, from_tuple_definition: bool) -> StructWireShape<'a> {
    if from_tuple_definition {
        // `export_type` synthesises this from a `DataType::Tuple`, which serde
        // always writes as an array -- even a one-element tuple.
        let Fields::Unnamed(fields) = &strct.fields else {
            unreachable!("a tuple definition is built with unnamed fields")
        };
        return StructWireShape::Sequence(fields.fields.iter().enumerate().collect());
    }

    match &strct.fields {
        Fields::Unit => StructWireShape::Unit,
        Fields::Named(_) => StructWireShape::Keyed,
        Fields::Unnamed(fields) => match fields.fields.as_slice() {
            [] => StructWireShape::Sequence(Vec::new()),
            [field] => StructWireShape::Newtype(field),
            fields => StructWireShape::Sequence(fields.iter().enumerate().collect()),
        },
    }
}

/// A live element of a newtype or tuple struct's wire sequence.
struct WireElement<'a> {
    /// The generated Swift property name: `value` for a newtype, `field{i}`
    /// (using the declared index) for a tuple.
    property: String,
    /// The declared field, which carries the element's optionality.
    field: &'a Field,
    /// The element's datatype with any `Nullable` unwrapped, so the property
    /// type and the container `decode` call agree on optionality.
    ty: &'a DataType,
    /// Whether the wire value may be `null` (`Option<T>`).
    nullable: bool,
    /// Whether serde may omit the element from the serialized sequence
    /// (`#[serde(skip_serializing_if = ...)]`).
    omittable: bool,
}

impl WireElement<'_> {
    /// Whether the element may be absent from the serialized sequence.
    ///
    /// A `skip_serializing_if` element is omitted whenever it is nil. A
    /// `#[serde(default)]` element with a non-`Option` datatype is also
    /// omittable on encode: Swift cannot know the Rust default, so a nil value
    /// is only representable by dropping the element. A defaulted `Option<T>`
    /// is *not* omittable — serde writes it as `null`.
    fn may_be_absent(&self) -> bool {
        self.omittable || (self.field.optional && !self.nullable)
    }
}

fn wire_elements<'a>(
    struct_name: &str,
    fields: &[(usize, &'a Field)],
    newtype: bool,
) -> Result<Vec<WireElement<'a>>, Error> {
    let mut elements = Vec::new();
    for (index, field) in fields {
        // A skipped slot (`ty: None`) preserves the declared arity but never
        // reaches the wire.
        let Some(ty) = field_decode_type(field) else {
            continue;
        };
        if unsupported_payload(ty) {
            return Err(Error::UnsupportedType(format!(
                "struct `{struct_name}` has an element that Swift's `Codable` cannot encode \
                 (a tuple or empty payload)"
            )));
        }
        elements.push(WireElement {
            property: if newtype {
                "value".to_string()
            } else {
                format!("field{index}")
            },
            field,
            ty,
            nullable: matches!(field.ty.as_ref(), Some(DataType::Nullable(_))),
            omittable: field
                .attributes
                .contains_key("specta_serde:serialize_omission"),
        });
    }
    Ok(elements)
}

/// The Swift type of a wire element's generated property, including the `?` a
/// trailing omittable element needs.
fn element_property_type(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    element: &WireElement<'_>,
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    let original = element
        .field
        .ty
        .as_ref()
        .expect("a live element has a type");
    let base = datatype_to_swift(swift, format, types, original, generic_scope)?;
    Ok(format!(
        "{base}{}",
        optional_suffix(element.field, original)
    ))
}

/// The Swift type to pass to `decode`: the element's `Nullable` is unwrapped and
/// re-applied as `?` so a `null` decodes to `nil` without a second `?`.
fn element_decode_type(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    element: &WireElement<'_>,
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    let base = datatype_to_swift(swift, format, types, element.ty, generic_scope)?;
    Ok(if element.nullable {
        format!("{base}?")
    } else {
        base
    })
}

/// Render a unit struct's body. serde writes `null` for a unit struct, whereas
/// the synthesised keyed `Codable` would write `{}`.
fn unit_struct_body(struct_name: &str) -> String {
    let mut body = String::new();
    body.push_str("    public init() {}\n\n");
    body.push_str("    public init(from decoder: Decoder) throws {\n");
    body.push_str("        let container = try decoder.singleValueContainer()\n");
    body.push_str("        if !container.decodeNil() {\n");
    body.push_str(&format!(
        "            throw DecodingError.dataCorrupted(DecodingError.Context(codingPath: decoder.codingPath, debugDescription: \"Expected null for unit struct {struct_name}\"))\n"
    ));
    body.push_str("        }\n");
    body.push_str("    }\n\n");
    body.push_str("    public func encode(to encoder: Encoder) throws {\n");
    body.push_str("        var container = encoder.singleValueContainer()\n");
    body.push_str("        try container.encodeNil()\n");
    body.push_str("    }\n");
    body
}

/// Render the `Codable` conformance for an enum with no variants.
///
/// Swift cannot synthesise `Codable` for an empty case list, so both
/// requirements are written out. Decoding always throws, and `switch self {}`
/// is exhaustive because no case can match. The extension carries no generic
/// parameters: the conformance holds whatever they are, since the type has no
/// values to encode.
fn uninhabited_enum_codable(type_name: &str) -> String {
    let mut extension = String::new();
    extension.push_str(&format!("\nextension {type_name}: Codable {{\n"));
    extension.push_str("    public init(from decoder: Decoder) throws {\n");
    extension.push_str("        let container = try decoder.singleValueContainer()\n");
    extension.push_str("        throw DecodingError.dataCorruptedError(\n");
    extension.push_str("            in: container,\n");
    extension.push_str(&format!(
        "            debugDescription: \"{type_name} has no cases, so no value decodes as one\"\n"
    ));
    extension.push_str("        )\n");
    extension.push_str("    }\n\n");
    extension.push_str("    public func encode(to encoder: Encoder) throws {\n");
    extension.push_str("        switch self {}\n");
    extension.push_str("    }\n");
    extension.push_str("}\n");
    extension
}

/// Render a genuine newtype struct's body: serde delegates straight to the inner
/// value, so the codec uses a single-value container.
fn newtype_struct_body(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    owner: &NamedDataType,
    struct_name: &str,
    field: &Field,
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    let Some(element) = wire_elements(struct_name, &[(0, field)], true)?
        .into_iter()
        .next()
    else {
        // The sole declared field is skipped. serde ignores `skip` on a
        // newtype's only field, so this cannot be a serde-shaped datatype; the
        // keyed `Codable` that would otherwise be emitted silently disagrees
        // with the wire.
        return Err(Error::UnsupportedType(format!(
            "newtype struct `{struct_name}` has no live field, which Swift's `Codable` cannot \
             express"
        )));
    };

    // serde ignores `#[serde(default)]` on a newtype's only field, so it must
    // not make the property optional; a `Nullable` already renders as `T?`.
    let original = field.ty.as_ref().expect("a live element has a type");
    let property_type = datatype_to_swift(swift, format, types, original, generic_scope.clone())?;
    let decode_type = element_decode_type(swift, format, types, &element, generic_scope)?;

    let in_deprecated = owner.deprecated.is_some();
    let silence = silence_deprecations(field_needs_silence(types, field, in_deprecated));
    let mut body = String::new();
    push_field_metadata(
        &mut body,
        field,
        field_names_deprecated(types, field, in_deprecated),
    );
    body.push_str(&format!(
        "    {} value: {property_type}\n\n",
        property_declaration(types, Some(owner), field)
    ));
    body.push_str(&format!(
        "{silence}    public init(value: {property_type}) {{\n        self.value = value\n    }}\n\n"
    ));
    body.push_str(&format!(
        "{silence}    public init(from decoder: Decoder) throws {{\n"
    ));
    body.push_str("        let container = try decoder.singleValueContainer()\n");
    body.push_str(&format!(
        "        self.value = try container.decode({decode_type}.self)\n"
    ));
    body.push_str("    }\n\n");
    body.push_str(&format!(
        "{silence}    public func encode(to encoder: Encoder) throws {{\n"
    ));
    body.push_str("        var container = encoder.singleValueContainer()\n");
    body.push_str("        try container.encode(value)\n");
    body.push_str("    }\n");
    Ok(body)
}

/// Render a tuple struct's body: serde writes a JSON array, so the codec uses an
/// unkeyed container. Skipped slots are omitted (serde compacts the sequence)
/// and a trailing run of omittable elements is decoded by container exhaustion
/// rather than an unconditional `Optional`.
fn sequence_struct_body(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    owner: &NamedDataType,
    struct_name: &str,
    fields: &[(usize, &Field)],
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    let elements = wire_elements(struct_name, fields, false)?;
    let in_deprecated = owner.deprecated.is_some();
    let silence = silence_deprecations(
        elements
            .iter()
            .any(|element| field_needs_silence(types, element.field, in_deprecated)),
    );

    let mut body = String::new();
    let mut parameters = Vec::new();
    let mut assignments = Vec::new();
    for element in &elements {
        let property_type =
            element_property_type(swift, format, types, element, generic_scope.clone())?;
        push_field_metadata(
            &mut body,
            element.field,
            field_names_deprecated(types, element.field, in_deprecated),
        );
        body.push_str(&format!(
            "    {} {}: {property_type}\n",
            property_declaration(types, Some(owner), element.field),
            element.property
        ));
        parameters.push(format!("{}: {property_type}", element.property));
        assignments.push(format!(
            "        self.{} = {}",
            element.property, element.property
        ));
    }

    if elements.is_empty() {
        body.push_str("    public init() {}\n\n");
    } else {
        body.push('\n');
        body.push_str(&format!(
            "{silence}    public init({}) {{\n{}\n    }}\n\n",
            parameters.join(", "),
            assignments.join("\n")
        ));
    }
    body.push_str(&format!(
        "{silence}    public init(from decoder: Decoder) throws {{\n"
    ));
    if elements.is_empty() {
        body.push_str("        let container = try decoder.unkeyedContainer()\n");
        body.push_str("        if !container.isAtEnd {\n");
        body.push_str("            throw DecodingError.dataCorrupted(DecodingError.Context(codingPath: decoder.codingPath, debugDescription: \"Expected an empty array\"))\n");
        body.push_str("        }\n");
    } else {
        body.push_str("        var container = try decoder.unkeyedContainer()\n");
        for element in &elements {
            let decode_type =
                element_decode_type(swift, format, types, element, generic_scope.clone())?;
            if element.field.optional {
                let property_type =
                    element_property_type(swift, format, types, element, generic_scope.clone())?;
                body.push_str(&format!(
                    "        let {}: {property_type}\n",
                    element.property
                ));
                body.push_str("        if container.isAtEnd {\n");
                body.push_str(&format!("            {} = nil\n", element.property));
                body.push_str("        } else {\n");
                body.push_str(&format!(
                    "            {} = try container.decode({decode_type}.self)\n",
                    element.property
                ));
                body.push_str("        }\n");
            } else {
                body.push_str(&format!(
                    "        let {} = try container.decode({decode_type}.self)\n",
                    element.property
                ));
            }
        }
        let arguments = elements
            .iter()
            .map(|element| format!("{}: {}", element.property, element.property))
            .collect::<Vec<_>>()
            .join(", ");
        body.push_str(&format!("        self.init({arguments})\n"));
    }
    body.push_str("    }\n\n");

    body.push_str(&format!(
        "{silence}    public func encode(to encoder: Encoder) throws {{\n"
    ));
    if elements.is_empty() {
        body.push_str("        _ = encoder.unkeyedContainer()\n");
    } else {
        body.push_str("        var container = encoder.unkeyedContainer()\n");
        for (index, element) in elements.iter().enumerate() {
            if !element.may_be_absent() {
                body.push_str(&format!(
                    "        try container.encode({})\n",
                    element.property
                ));
                continue;
            }

            body.push_str(&format!(
                "        if let {} = {} {{\n",
                element.property, element.property
            ));
            body.push_str(&format!(
                "            try container.encode({})\n",
                element.property
            ));

            // Only a nil *suffix* may be omitted: serde's sequence format has
            // no way to express a gap, so a nil element followed by a present
            // one would silently shift every following value.
            let later = &elements[index + 1..];
            let throw = format!(
                "            throw EncodingError.invalidValue(self, EncodingError.Context(codingPath: encoder.codingPath, debugDescription: \"`{}` is nil but a later element is present, which serde's sequence format cannot represent\"))\n",
                element.property
            );
            if later.is_empty() {
                body.push_str("        }\n");
            } else if later.iter().any(|later| !later.may_be_absent()) {
                // A later element is always present.
                body.push_str("        } else {\n");
                body.push_str(&throw);
                body.push_str("        }\n");
            } else {
                let condition = later
                    .iter()
                    .map(|later| format!("{} != nil", later.property))
                    .collect::<Vec<_>>()
                    .join(" || ");
                body.push_str(&format!("        }} else if {condition} {{\n"));
                body.push_str(&throw);
                body.push_str("        }\n");
            }
        }
    }
    body.push_str("    }\n");
    Ok(body)
}

/// Convert enum types to Swift.
fn enum_to_swift(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    e: &specta::datatype::Enum,
    generic_scope: Vec<Generic>,
    named: Option<&NamedDataType>,
) -> Result<String, Error> {
    let enum_name = named.map(|ndt| swift.naming.convert(&ndt.name));
    let enum_name = enum_name.as_deref();
    // An inline enum with no variants is uninhabited, which Swift names `Never`. A named
    // one is declared as an empty enum by the caller instead, but this path only builds
    // the type to splice in, so it would otherwise splice in nothing at all.
    if enum_name.is_none() && e.variants.iter().all(|(_, variant)| variant.skip) {
        return Ok("Never".to_owned());
    }

    let mut result = String::new();

    // A named enum's variant wrapper structs repeat the enum's generic
    // parameters, so a case payload has to pass them through.
    let wrapper_arguments = match enum_name {
        Some(_) => generic_arguments(&generic_scope),
        None => String::new(),
    };

    // Check if this is a string enum
    let is_string_enum = resolved_string_enum(e).is_some();

    for (original_variant_name, variant) in &e.variants {
        if variant.skip {
            continue;
        }

        let variant_name = swift
            .naming
            .convert_enum_case(original_variant_name.as_ref());
        // A unit case never reaches this keyword, as it has no associated value.
        let case = match named {
            Some(ndt) if InlineSearch::case_is_indirect(types, ndt, &variant.fields) => {
                "indirect case"
            }
            _ => "case",
        };

        // Every live variant renders exactly one `case` below.
        if let Some(ndt) = named {
            push_docs(&mut result, "    ", &variant_docs(variant));
            push_deprecated(
                &mut result,
                "    ",
                variant.deprecated.as_ref(),
                "This variant is deprecated",
            );
            // A case carrying a wrapper struct names the wrapper, whose own
            // properties are silenced instead.
            result.push_str(silence_deprecations(
                ndt.deprecated.is_none()
                    && variant.deprecated.is_none()
                    && wrapper_fields(e, original_variant_name, variant).is_none()
                    && fields_name_deprecated_type(types, &variant.fields),
            ));
        }

        match &variant.fields {
            specta::datatype::Fields::Unit => {
                if is_string_enum {
                    let raw_value = enum_string_raw_value(variant)
                        .unwrap_or_else(|| original_variant_name.as_ref());
                    result.push_str(&format!("    case {} = \"{}\"\n", variant_name, raw_value));
                } else {
                    result.push_str(&format!("    case {}\n", variant_name));
                }
            }
            specta::datatype::Fields::Unnamed(fields) => {
                if is_string_enum {
                    let raw_value = enum_string_raw_value(variant)
                        .unwrap_or_else(|| original_variant_name.as_ref());
                    result.push_str(&format!("    case {} = \"{}\"\n", variant_name, raw_value));
                } else if fields.fields.is_empty()
                    || is_unit_like_newtype(fields)
                    || is_untagged(e)
                        && matches!(fields.fields.as_slice(), [field] if field.ty.as_ref().is_some_and(is_untagged_null))
                {
                    result.push_str(&format!("    case {}\n", variant_name));
                } else {
                    // A skipped field never reaches the wire, and serde writes
                    // a tuple variant without live fields as `[]`, which a
                    // case cannot carry.
                    let live = live_unnamed(fields);
                    if live.is_empty() {
                        return Err(Error::UnsupportedType(format!(
                            "variant `{original_variant_name}` has a payload that Swift's `Codable` cannot encode"
                        )));
                    }
                    let types_str = live
                        .into_iter()
                        .map(|ty| {
                            datatype_to_swift(swift, format, types, ty, generic_scope.clone())
                        })
                        .collect::<std::result::Result<Vec<_>, _>>()?
                        .join(", ");
                    result.push_str(&format!("    {case} {variant_name}({types_str})\n"));
                }
            }
            specta::datatype::Fields::Named(fields) => {
                if let Some(tag) = variant_tag(variant) {
                    // Internally and adjacently tagged variants carry their
                    // discriminant in a field; a payload-less variant is a plain
                    // case and the rest wrap their payload in a struct.
                    let payload = tagged_payload(variant, tag.key);
                    if payload.fields.is_empty() && payload.content_key.is_none() {
                        result.push_str(&format!("    case {}\n", variant_name));
                    } else {
                        let struct_name =
                            variant_wrapper_name(enum_name.unwrap_or(""), original_variant_name);
                        result.push_str(&format!(
                            "    {case} {variant_name}({struct_name}{wrapper_arguments})\n"
                        ));
                    }
                } else if fields.fields.is_empty() {
                    result.push_str(&format!("    case {}\n", variant_name));
                } else if !should_emit_variant_wrapper(e, original_variant_name, variant) {
                    let payload = serde_variant_payload(e, original_variant_name, variant)
                        .expect("serde payload variants should contain a payload");

                    if is_unit_payload(payload) {
                        result.push_str(&format!("    case {}\n", variant_name));
                    } else {
                        let payload_ty = enum_payload_to_swift_type(
                            swift,
                            format,
                            types,
                            original_variant_name,
                            payload,
                            &generic_scope,
                        )?;
                        result.push_str(&format!("    {case} {variant_name}({payload_ty})\n"));
                    }
                } else {
                    // Generate struct for named fields
                    // Use the original variant name for PascalCase struct name
                    let struct_name =
                        variant_wrapper_name(enum_name.unwrap_or(""), original_variant_name);

                    // Generate enum case that references the struct
                    result.push_str(&format!(
                        "    {case} {variant_name}({struct_name}{wrapper_arguments})\n"
                    ));
                }
            }
        }
    }

    Ok(result)
}

/// Generate struct definitions for enum variants with named fields
fn generate_enum_structs(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    e: &specta::datatype::Enum,
    generic_scope: Vec<Generic>,
    generics: &[GenericDefinition],
    enum_name: &str,
    deprecation: &str,
) -> Result<String, Error> {
    let mut result = String::new();

    for (original_variant_name, variant) in &e.variants {
        if variant.skip {
            continue;
        }

        let Some(wrapper) = wrapper_fields(e, original_variant_name, variant) else {
            continue;
        };

        let struct_name = variant_wrapper_name(enum_name, original_variant_name);

        // Generate struct definition with custom CodingKeys for field name mapping
        let mut protocols = vec!["Codable"];
        protocols.extend(sendable_conformance(generics));
        let (parameters, generic_where) = generic_parameters(swift, generics);
        result.push('\n');
        push_docs(&mut result, "", &variant.docs);
        // A wrapper only exists for its enum, so it shares the enum's
        // deprecation; otherwise naming a recursive enum in it would warn.
        result.push_str(deprecation);
        result.push_str(&format!(
            "public struct {}{}: {}{} {{\n",
            struct_name,
            parameters,
            swift.conformance_list(&protocols),
            generic_where
        ));

        // Generate struct fields
        let mut field_mappings = Vec::new();
        for (original_field_name, field) in &wrapper {
            if let Some(ty) = field.ty.as_ref() {
                if field.attributes.contains_key("serde:field:flatten") {
                    return Err(Error::UnsupportedType(format!(
                        "variant `{original_variant_name}` flattens field `{original_field_name}` \
                         into the variant, which the Swift exporter cannot express"
                    )));
                }

                if unsupported_payload_field(field) {
                    return Err(Error::UnsupportedType(format!(
                        "variant `{original_variant_name}` has a field `{original_field_name}` that \
                         Swift's `Codable` cannot encode (a tuple or empty payload)"
                    )));
                }

                let field_type =
                    datatype_to_swift(swift, format, types, ty, generic_scope.clone())?;
                let optional_marker = keyed_optional_suffix(field, ty, field_rust_nullable(field));
                let swift_field_name = swift.naming.convert_field(original_field_name);
                push_field_metadata(
                    &mut result,
                    field,
                    field_names_deprecated(types, field, !deprecation.is_empty()),
                );
                result.push_str(&format!(
                    "    public let {}: {}{}\n",
                    swift_field_name, field_type, optional_marker
                ));
                field_mappings.push((swift_field_name, original_field_name.to_string()));
            }
        }

        // Generate custom CodingKeys if field names were converted
        let needs_custom_coding_keys = field_mappings
            .iter()
            .any(|(swift_name, rust_name)| swift_name != rust_name);
        if needs_custom_coding_keys {
            result.push_str("\n    private enum CodingKeys: String, CodingKey {\n");
            for (swift_name, rust_name) in &field_mappings {
                result.push_str(&format!(
                    "        case {} = \"{}\"\n",
                    swift_name, rust_name
                ));
            }
            result.push_str("    }\n");
        }

        result.push_str("}\n");
        result.push_str(&sendable_conditional_conformance(&struct_name, generics));
    }

    Ok(result)
}

/// Convert a serde wire name to PascalCase for a generated Swift declaration.
///
/// Variants reach the exporter under their serde name, which `rename_all` may
/// have turned into snake_case, kebab-case or camelCase. Splitting on the
/// separators and capitalising each word keeps camelCase's inner capitals
/// (`notFound` becomes `NotFound`, not `Notfound`).
fn to_pascal_case(s: &str) -> String {
    let words = s
        .split(['_', '-'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();

    // An all-caps word in a multi-word name was produced by a SCREAMING rule,
    // so its capitals carry no meaning and only the first letter should stay
    // uppercase. A lone all-caps word is more likely an acronym (`HTTP`) and is
    // preserved as-is.
    let shouting = words.len() > 1;

    words
        .into_iter()
        .map(|word| {
            let mut chars = word.chars();
            let Some(first) = chars.next() else {
                return String::new();
            };
            let rest = chars.as_str();
            let rest = if shouting && word.chars().all(|c| !c.is_alphabetic() || c.is_uppercase()) {
                rest.to_lowercase()
            } else {
                rest.to_string()
            };
            first.to_uppercase().chain(rest.chars()).collect()
        })
        .collect()
}

/// Convert tuple types to Swift.
fn tuple_to_swift(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    t: &specta::datatype::Tuple,
    generic_scope: Vec<Generic>,
) -> Result<String, Error> {
    if t.elements.is_empty() {
        Ok("Void".to_string())
    } else if t.elements.len() == 1 {
        datatype_to_swift(swift, format, types, &t.elements[0], generic_scope)
    } else {
        let types_str = t
            .elements
            .iter()
            .map(|e| datatype_to_swift(swift, format, types, e, generic_scope.clone()))
            .collect::<std::result::Result<Vec<_>, _>>()?
            .join(", ");
        Ok(format!("({})", types_str))
    }
}

/// Convert reference types to Swift.
fn reference_to_swift(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    r: &specta::datatype::Reference,
    generic_scope: &[Generic],
) -> Result<String, Error> {
    match r {
        Reference::Named(r) => {
            let Some(ndt) = types.get(r) else {
                return Err(Error::InvalidIdentifier(
                    "Reference to unknown type".to_string(),
                ));
            };

            if let NamedReferenceType::Inline { dt, .. } = &r.inner
                && !matches!(dt.as_ref(), DataType::Enum(_))
                && !contains_recursive_reference(dt)
            {
                // Swift has no anonymous struct type to splice in, so an inline
                // struct names its own declaration, which encodes identically.
                // A generic one has no generic arguments left to name it with.
                if let DataType::Struct(strct) = dt.as_ref()
                    && !is_duration_struct(strct)
                {
                    return match &ndt.ty {
                        Some(_) if ndt.generics.is_empty() => Ok(swift.naming.convert(&ndt.name)),
                        _ => Err(Error::UnsupportedType(format!(
                            "`#[specta(inline)]` struct `{}` has no Swift declaration to \
                             inline, as Swift has no anonymous struct types",
                            ndt.name
                        ))),
                    };
                }
                return datatype_to_swift(swift, format, types, dt, generic_scope.to_vec());
            }

            let generics = match &r.inner {
                NamedReferenceType::Reference { generics, .. } => generics.as_slice(),
                NamedReferenceType::Inline { .. } | NamedReferenceType::Recursive(_) => &[],
            };

            let name = swift.naming.convert(&ndt.name);

            if ndt.name.as_ref() == "String" {
                return Ok("String".to_string());
            }

            if ndt.name.as_ref() == "Vec"
                && let [(_, element)] = generics
            {
                let element =
                    datatype_to_swift(swift, format, types, element, generic_scope.to_vec())?;
                return Ok(format!("[{element}]"));
            }

            if generics.is_empty() {
                Ok(name)
            } else {
                let generics = generics
                    .iter()
                    .map(|(_, t)| {
                        datatype_to_swift(swift, format, types, t, generic_scope.to_vec())
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?
                    .join(", ");
                Ok(format!("{}<{}>", name, generics))
            }
        }
        Reference::Opaque(_) => Err(Error::UnsupportedType(
            "Opaque references are not supported by Swift exporter".to_string(),
        )),
    }
}

/// Convert generic types to Swift.
fn generic_to_swift(
    g: &specta::datatype::GenericReference,
    generic_scope: &[Generic],
) -> Result<String, Error> {
    generic_scope
        .iter()
        .find_map(|generic| (generic.reference() == *g).then(|| generic.name().to_string()))
        .ok_or_else(|| Error::GenericConstraint(format!("Unresolved generic reference: {g:?}")))
}

/// Generate a custom `Codable` implementation that matches the serde wire
/// format `specta-serde` baked into the enum's shape.
fn generate_enum_codable_impl(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    e: &specta::datatype::Enum,
    generic_scope: Vec<Generic>,
    enum_name: &str,
    silence: &str,
) -> Result<String, Error> {
    if is_untagged(e) {
        return generate_untagged_enum_codable(
            swift,
            format,
            types,
            e,
            generic_scope,
            enum_name,
            silence,
        );
    }

    // Internal and adjacent tagging name the variant in a tag field; external
    // tagging uses the variant name as the sole object key instead.
    let tags = e
        .variants
        .iter()
        .filter(|(_, variant)| !variant.skip)
        .map(|(_, variant)| variant_tag(variant).map(|tag| tag.key))
        .collect::<Vec<_>>();
    let first = tags.first().copied().flatten();

    let tag_key = match first {
        Some(key) if tags.iter().all(|tag| *tag == Some(key)) => key,
        // Some variants are tagged and others are not (variant-level
        // `#[serde(untagged)]`, or a `#[serde(other)]` tag widened to a plain
        // string). Neither shape maps onto a single Swift `Codable`.
        Some(_) => {
            return Err(Error::UnsupportedType(format!(
                "enum `{enum_name}` mixes tagged and untagged serde variants, which the Swift \
                 exporter cannot express as one `Codable`"
            )));
        }
        None if tags.iter().any(Option::is_some) => {
            return Err(Error::UnsupportedType(format!(
                "enum `{enum_name}` has a serde tag that the Swift exporter cannot recover"
            )));
        }
        None => {
            return generate_external_enum_codable(
                swift,
                format,
                types,
                e,
                generic_scope,
                enum_name,
                silence,
            );
        }
    };

    generate_tagged_enum_codable(
        swift,
        format,
        types,
        e,
        generic_scope,
        enum_name,
        tag_key,
        silence,
    )
}

/// Generate the `Codable` conformance for an internally or adjacently tagged
/// enum, whose variants all share a discriminant field.
fn generate_tagged_enum_codable(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    e: &specta::datatype::Enum,
    generic_scope: Vec<Generic>,
    enum_name: &str,
    tag_key: &str,
    silence: &str,
) -> Result<String, Error> {
    let mut result = String::new();

    // The variant wrapper structs repeat the enum's generic parameters, so a
    // reference to one has to pass them through.
    let wrapper_arguments = generic_arguments(&generic_scope);

    result.push_str(&format!(
        "\n// MARK: - {} Codable Implementation\n",
        enum_name
    ));
    result.push_str(&format!("extension {}: Codable {{\n", enum_name));

    // Wire keys are looked up by their serde name, so a dynamic key type avoids
    // synthesising a `CodingKeys` case per field (and the collisions between
    // variants that would come with it).
    result.push_str("    private struct CodingKeys: CodingKey {\n");
    result.push_str("        let stringValue: String\n");
    result.push_str("        var intValue: Int? { nil }\n");
    result.push_str("        init(_ stringValue: String) { self.stringValue = stringValue }\n");
    result.push_str("        init?(stringValue: String) { self.stringValue = stringValue }\n");
    result.push_str("        init?(intValue: Int) { nil }\n");
    result.push_str("    }\n\n");

    // Generate init(from decoder:)
    result.push_str(silence);
    result.push_str("    public init(from decoder: Decoder) throws {\n");
    result.push_str("        let container = try decoder.container(keyedBy: CodingKeys.self)\n");
    result.push_str(&format!(
        "        let tag = try container.decode(String.self, forKey: CodingKeys({}))\n",
        swift_string_literal(tag_key)
    ));
    result.push_str("        switch tag {\n");

    for (original_variant_name, variant) in &e.variants {
        if variant.skip {
            continue;
        }

        let Some(tag) = variant_tag(variant) else {
            continue;
        };
        let case_name = swift
            .naming
            .convert_enum_case(original_variant_name.as_ref());
        let payload = tagged_payload(variant, tag.key);

        result.push_str(&format!(
            "        case {}:\n",
            swift_string_literal(tag.value)
        ));

        if let Some(content_key) = payload.content_key {
            let struct_name = variant_wrapper_name(enum_name, original_variant_name);
            result.push_str(&format!(
                "            let data = try container.decode({struct_name}{wrapper_arguments}.self, forKey: CodingKeys({}))\n",
                swift_string_literal(content_key)
            ));
            result.push_str(&format!("            self = .{}(data)\n", case_name));
            continue;
        }

        if payload.fields.is_empty() {
            result.push_str(&format!("            self = .{}\n", case_name));
            continue;
        }

        let struct_name = variant_wrapper_name(enum_name, original_variant_name);
        let mut arguments = Vec::new();
        for (field_name, field) in &payload.fields {
            let Some(ty) = field_decode_type(field) else {
                continue;
            };
            if unsupported_payload_field(field) {
                return Err(Error::UnsupportedType(format!(
                    "variant `{original_variant_name}` has a field `{field_name}` that Swift's \
                     `Codable` cannot encode (a tuple or empty payload)"
                )));
            }

            let field_type = datatype_to_swift(swift, format, types, ty, generic_scope.clone())?;
            let swift_field_name = swift.naming.convert_field(field_name);
            // Appending to a backticked identifier (`` `default`Value ``) does
            // not parse, so build the binding from the raw name.
            let binding = format!("{}Value", swift_field_name.trim_matches('`'));
            let decode = if field_may_be_absent_on_decode(field, false) {
                format!(
                    "try container.decodeIfPresent({}.self, forKey: CodingKeys({}))",
                    field_type,
                    swift_string_literal(field_name)
                )
            } else {
                format!(
                    "try container.decode({}.self, forKey: CodingKeys({}))",
                    field_type,
                    swift_string_literal(field_name)
                )
            };
            result.push_str(&format!("            let {} = {}\n", binding, decode));
            // Argument labels are not identifier positions, so an escaped
            // keyword there is unnecessary (and warns).
            arguments.push(format!(
                "{}: {}",
                swift_field_name.trim_matches('`'),
                binding
            ));
        }
        result.push_str(&format!(
            "            self = .{}({struct_name}{wrapper_arguments}({}))\n",
            case_name,
            arguments.join(", ")
        ));
    }

    result.push_str("        default:\n");
    if swift.unknown_variants {
        let case = unknown_case_name(swift, e);
        if let Some(content_key) = adjacent_content_key(e) {
            // Adjacent tagging nests the payload under its `content` key, so
            // keep it there (absent for a unit-like unknown variant).
            result.push_str(&format!(
                "            let content = try container.decodeIfPresent(JSONValue.self, forKey: CodingKeys({}))\n",
                swift_string_literal(content_key)
            ));
            result.push_str(&format!(
                "            self = .{}(tag: tag, content: content)\n",
                case
            ));
        } else {
            // Internal tagging merges the payload into the tag's object, so the
            // unknown payload is every other field.
            result.push_str("            var content: [String: JSONValue] = [:]\n");
            result.push_str(&format!(
                "            for key in container.allKeys where key.stringValue != {} {{\n",
                swift_string_literal(tag_key)
            ));
            result.push_str("                content[key.stringValue] = try container.decode(JSONValue.self, forKey: key)\n");
            result.push_str("            }\n");
            result.push_str(&format!(
                "            self = .{}(tag: tag, content: .object(content))\n",
                case
            ));
        }
    } else {
        result.push_str("            throw DecodingError.dataCorrupted(DecodingError.Context(codingPath: decoder.codingPath, debugDescription: \"Unknown variant \\(tag)\"))\n");
    }
    result.push_str("        }\n");
    result.push_str("    }\n\n");

    // Generate encode(to encoder:)
    result.push_str(silence);
    result.push_str("    public func encode(to encoder: Encoder) throws {\n");
    result.push_str("        var container = encoder.container(keyedBy: CodingKeys.self)\n");
    result.push_str("        switch self {\n");

    for (original_variant_name, variant) in &e.variants {
        if variant.skip {
            continue;
        }

        let Some(tag) = variant_tag(variant) else {
            continue;
        };
        let case_name = swift
            .naming
            .convert_enum_case(original_variant_name.as_ref());
        let payload = tagged_payload(variant, tag.key);
        let has_payload = payload.content_key.is_some() || !payload.fields.is_empty();
        // A payload of only skipped fields still has an associated value, but
        // nothing to encode from it.
        let uses_data = payload.content_key.is_some()
            || payload.fields.iter().any(|(_, field)| field.ty.is_some());
        let binding = match (has_payload, uses_data) {
            (false, _) => "",
            (true, true) => "(let data)",
            (true, false) => "(_)",
        };

        result.push_str(&format!("        case .{}{}:\n", case_name, binding));
        result.push_str(&format!(
            "            try container.encode({}, forKey: CodingKeys({}))\n",
            swift_string_literal(tag.value),
            swift_string_literal(tag_key)
        ));

        if let Some(content_key) = payload.content_key {
            result.push_str(&format!(
                "            try container.encode(data, forKey: CodingKeys({}))\n",
                swift_string_literal(content_key)
            ));
            continue;
        }

        for (field_name, field) in &payload.fields {
            if field.ty.is_none() {
                continue;
            }
            let swift_field_name = swift.naming.convert_field(field_name);
            // serde omits a `#[serde(skip_serializing_if = ...)]` field and a
            // defaulted non-`Option` field (Swift cannot know the Rust default),
            // but writes a nil `Option<T>` as `null`.
            let encode = if field_may_be_absent(field) {
                "encodeIfPresent"
            } else {
                "encode"
            };
            result.push_str(&format!(
                "            try container.{}(data.{}, forKey: CodingKeys({}))\n",
                encode,
                swift_field_name,
                swift_string_literal(field_name)
            ));
        }
    }

    // The catch-all writes back exactly what it read: the tag, then its payload
    // in the position the representation puts it.
    if swift.unknown_variants {
        let case = unknown_case_name(swift, e);
        result.push_str(&format!("        case .{}(let tag, let content):\n", case));
        result.push_str(&format!(
            "            try container.encode(tag, forKey: CodingKeys({}))\n",
            swift_string_literal(tag_key)
        ));
        if let Some(content_key) = adjacent_content_key(e) {
            result.push_str("            if let content {\n");
            result.push_str(&format!(
                "                try container.encode(content, forKey: CodingKeys({}))\n",
                swift_string_literal(content_key)
            ));
            result.push_str("            }\n");
        } else {
            result.push_str("            if case .object(let fields) = content {\n");
            result.push_str("                for (key, value) in fields {\n");
            result.push_str(
                "                    try container.encode(value, forKey: CodingKeys(key))\n",
            );
            result.push_str("                }\n");
            result.push_str("            }\n");
        }
    }

    result.push_str("        }\n");
    result.push_str("    }\n");
    result.push_str("}\n");

    Ok(result)
}

/// Generate custom Codable implementation for externally tagged enums.
fn generate_external_enum_codable(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    e: &specta::datatype::Enum,
    generic_scope: Vec<Generic>,
    enum_name: &str,
    silence: &str,
) -> Result<String, Error> {
    let mut result = String::new();

    // The variant wrapper structs repeat the enum's generic parameters, so a
    // reference to one has to pass them through.
    let wrapper_arguments = generic_arguments(&generic_scope);

    result.push_str(&format!(
        "\n// MARK: - {} Codable Implementation\n",
        enum_name
    ));
    result.push_str(&format!("extension {}: Codable {{\n", enum_name));

    // Generate CodingKeys enum
    result.push_str("    private enum CodingKeys: String, CodingKey {\n");
    for (original_variant_name, variant) in &e.variants {
        if variant.skip {
            continue;
        }
        let swift_case_name = swift
            .naming
            .convert_enum_case(original_variant_name.as_ref());
        result.push_str(&format!(
            "        case {} = \"{}\"\n",
            swift_case_name, original_variant_name
        ));
    }
    result.push_str("    }\n\n");

    // `CodingKeys` only knows the declared variants, so reading back an unknown
    // tag needs a key type that admits any string.
    if swift.unknown_variants {
        result.push_str("    private struct UnknownKeys: CodingKey {\n");
        result.push_str("        let stringValue: String\n");
        result.push_str("        var intValue: Int? { nil }\n");
        result.push_str("        init(_ stringValue: String) { self.stringValue = stringValue }\n");
        result.push_str("        init?(stringValue: String) { self.stringValue = stringValue }\n");
        result.push_str("        init?(intValue: Int) { nil }\n");
        result.push_str("    }\n\n");
    }

    // Externally tagged unit variants serialize as a bare string, while every
    // other variant is a single-key object, so try the string form first.
    let unit_variants: Vec<&str> = e
        .variants
        .iter()
        .filter(|(_, variant)| !variant.skip && is_external_unit_variant(variant))
        .map(|(name, _)| name.as_ref())
        .collect();

    // Generate init(from decoder:)
    result.push_str(silence);
    result.push_str("    public init(from decoder: Decoder) throws {\n");
    if !unit_variants.is_empty() {
        result.push_str(
            "        if let value = try? decoder.singleValueContainer().decode(String.self) {\n",
        );
        result.push_str("            switch value {\n");
        for name in &unit_variants {
            let swift_case_name = swift.naming.convert_enum_case(name);
            result.push_str(&format!(
                "            case {}:\n",
                swift_string_literal(name)
            ));
            result.push_str(&format!("                self = .{}\n", swift_case_name));
            result.push_str("                return\n");
        }
        result.push_str("            default:\n");
        if swift.unknown_variants {
            let case = unknown_case_name(swift, e);
            // A bare string is an unknown unit-like variant: keep the tag and
            // an absent payload.
            result.push_str(&format!(
                "                self = .{}(tag: value, content: nil)\n",
                case
            ));
            result.push_str("                return\n");
        } else {
            result.push_str("                break\n");
        }
        result.push_str("            }\n");
        result.push_str("        }\n\n");
    }
    result.push_str("        let container = try decoder.container(keyedBy: CodingKeys.self)\n");
    result.push_str("        \n");
    result.push_str("        if container.allKeys.count != 1 {\n");
    if swift.unknown_variants {
        let case = unknown_case_name(swift, e);
        // `CodingKeys` drops keys it does not declare, so an unknown object
        // shows no keys at all. Read it through the permissive key type.
        result.push_str(
            "            let unknownContainer = try decoder.container(keyedBy: UnknownKeys.self)\n",
        );
        result.push_str("            if unknownContainer.allKeys.count == 1, let key = unknownContainer.allKeys.first {\n");
        result.push_str(
            "                let content = try unknownContainer.decode(JSONValue.self, forKey: key)\n",
        );
        result.push_str(&format!(
            "                self = .{}(tag: key.stringValue, content: content)\n",
            case
        ));
        result.push_str("                return\n");
        result.push_str("            }\n");
    }
    result.push_str("            throw DecodingError.dataCorrupted(\n");
    result.push_str("                DecodingError.Context(codingPath: decoder.codingPath, debugDescription: \"Invalid number of keys found, expected one.\")\n");
    result.push_str("            )\n");
    result.push_str("        }\n\n");
    result.push_str("        let key = container.allKeys.first!\n");
    result.push_str("        switch key {\n");

    for (original_variant_name, variant) in &e.variants {
        if variant.skip {
            continue;
        }

        let swift_case_name = swift
            .naming
            .convert_enum_case(original_variant_name.as_ref());

        // serde writes an externally tagged tuple variant as a JSON array under
        // the variant key, so decode it from an unkeyed container.
        if let Some(elements) = tuple_payload_elements(e, original_variant_name, variant) {
            result.push_str(&format!("        case .{}:\n", swift_case_name));
            result.push_str(&format!(
                "            var nested = try container.nestedUnkeyedContainer(forKey: .{})\n",
                swift_case_name
            ));
            let mut bindings = Vec::new();
            for (index, ty) in elements.iter().enumerate() {
                let element_ty =
                    datatype_to_swift(swift, format, types, ty, generic_scope.clone())?;
                let binding = format!("value{index}");
                result.push_str(&format!(
                    "            let {binding} = try nested.decode({element_ty}.self)\n"
                ));
                bindings.push(binding);
            }
            result.push_str(&format!(
                "            self = .{}({})\n",
                swift_case_name,
                bindings.join(", ")
            ));
            continue;
        }

        match &variant.fields {
            specta::datatype::Fields::Unit => {
                result.push_str(&format!("        case .{}:\n", swift_case_name));
                result.push_str(&format!("            self = .{}\n", swift_case_name));
            }
            specta::datatype::Fields::Unnamed(fields) => {
                if fields.fields.is_empty() || is_unit_like_newtype(fields) {
                    result.push_str(&format!("        case .{}:\n", swift_case_name));
                    result.push_str(&format!("            self = .{}\n", swift_case_name));
                } else if let [field] = fields.fields.as_slice()
                    && let Some(ty) = field.ty.as_ref()
                {
                    let payload_ty =
                        datatype_to_swift(swift, format, types, ty, generic_scope.clone())?;
                    result.push_str(&format!("        case .{}:\n", swift_case_name));
                    result.push_str(&format!(
                        "            let data = try container.decode({}.self, forKey: .{})\n",
                        payload_ty, swift_case_name
                    ));
                    result.push_str(&format!("            self = .{}(data)\n", swift_case_name));
                } else {
                    // For tuple variants, decode as array
                    result.push_str(&format!("        case .{}:\n", swift_case_name));
                    result.push_str(&format!(
                        "            // TODO: Implement tuple variant decoding for {}\n",
                        swift_case_name
                    ));
                    result.push_str(
                        "            fatalError(\"Tuple variant decoding not implemented\")\n",
                    );
                }
            }
            specta::datatype::Fields::Named(_) => {
                if should_emit_variant_wrapper(e, original_variant_name, variant) {
                    let struct_name = variant_wrapper_name(enum_name, original_variant_name);

                    result.push_str(&format!("        case .{}:\n", swift_case_name));
                    result.push_str(&format!(
                        "            let data = try container.decode({struct_name}{wrapper_arguments}.self, forKey: .{})\n",
                        swift_case_name
                    ));
                    result.push_str(&format!("            self = .{}(data)\n", swift_case_name));
                } else {
                    let payload = serde_variant_payload(e, original_variant_name, variant)
                        .expect("serde payload variants should contain a payload");

                    result.push_str(&format!("        case .{}:\n", swift_case_name));
                    if is_unit_payload(payload) {
                        result.push_str(&format!("            self = .{}\n", swift_case_name));
                    } else {
                        let payload_ty = enum_payload_to_swift_type(
                            swift,
                            format,
                            types,
                            original_variant_name,
                            payload,
                            &generic_scope,
                        )?;
                        result.push_str(&format!(
                            "            let data = try container.decode({}.self, forKey: .{})\n",
                            payload_ty, swift_case_name
                        ));
                        result
                            .push_str(&format!("            self = .{}(data)\n", swift_case_name));
                    }
                }
            }
        }
    }

    result.push_str("        }\n");
    result.push_str("    }\n\n");

    // Generate encode(to encoder:)
    result.push_str(silence);
    result.push_str("    public func encode(to encoder: Encoder) throws {\n");
    result.push_str("        switch self {\n");

    for (original_variant_name, variant) in &e.variants {
        if variant.skip {
            continue;
        }

        let swift_case_name = swift
            .naming
            .convert_enum_case(original_variant_name.as_ref());

        // A tuple variant is written as a JSON array under the variant key.
        if let Some(elements) = tuple_payload_elements(e, original_variant_name, variant) {
            let bindings = (0..elements.len())
                .map(|index| format!("value{index}"))
                .collect::<Vec<_>>();
            result.push_str(&format!(
                "        case .{}({}):\n",
                swift_case_name,
                bindings
                    .iter()
                    .map(|binding| format!("let {binding}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            result.push_str(
                "            var container = encoder.container(keyedBy: CodingKeys.self)\n",
            );
            result.push_str(&format!(
                "            var nested = container.nestedUnkeyedContainer(forKey: .{})\n",
                swift_case_name
            ));
            for binding in &bindings {
                result.push_str(&format!("            try nested.encode({binding})\n"));
            }
            continue;
        }

        match &variant.fields {
            specta::datatype::Fields::Unit => {
                result.push_str(&format!("        case .{}:\n", swift_case_name));
                result.push_str("            var container = encoder.singleValueContainer()\n");
                result.push_str(&format!(
                    "            try container.encode({})\n",
                    swift_string_literal(original_variant_name)
                ));
            }
            specta::datatype::Fields::Unnamed(fields) => {
                if is_unit_like_newtype(fields) {
                    result.push_str(&format!("        case .{}:\n", swift_case_name));
                    result.push_str("            var container = encoder.singleValueContainer()\n");
                    result.push_str(&format!(
                        "            try container.encode({})\n",
                        swift_string_literal(original_variant_name)
                    ));
                    continue;
                } else if fields.fields.len() == 1 {
                    result.push_str(&format!("        case .{}(let data):\n", swift_case_name));
                    result.push_str(
                        "            var container = encoder.container(keyedBy: CodingKeys.self)\n",
                    );
                    result.push_str(&format!(
                        "            try container.encode(data, forKey: .{})\n",
                        swift_case_name
                    ));
                    continue;
                }

                // TODO: Handle tuple variants
                result.push_str(&format!("        case .{}:\n", swift_case_name));
                result.push_str(&format!(
                    "            // TODO: Implement tuple variant encoding for {}\n",
                    swift_case_name
                ));
                result.push_str(
                    "            fatalError(\"Tuple variant encoding not implemented\")\n",
                );
            }
            specta::datatype::Fields::Named(_) => {
                if should_emit_variant_wrapper(e, original_variant_name, variant) {
                    result.push_str(&format!("        case .{}(let data):\n", swift_case_name));
                    result.push_str(
                        "            var container = encoder.container(keyedBy: CodingKeys.self)\n",
                    );
                    result.push_str(&format!(
                        "            try container.encode(data, forKey: .{})\n",
                        swift_case_name
                    ));
                } else {
                    let payload = serde_variant_payload(e, original_variant_name, variant)
                        .expect("serde payload variants should contain a payload");

                    if is_unit_payload(payload) {
                        result.push_str(&format!("        case .{}:\n", swift_case_name));
                        result.push_str(
                            "            var container = encoder.singleValueContainer()\n",
                        );
                        result.push_str(&format!(
                            "            try container.encode({})\n",
                            swift_string_literal(original_variant_name)
                        ));
                    } else {
                        result.push_str(&format!("        case .{}(let data):\n", swift_case_name));
                        result.push_str(
                            "            var container = encoder.container(keyedBy: CodingKeys.self)\n",
                        );
                        result.push_str(&format!(
                            "            try container.encode(data, forKey: .{})\n",
                            swift_case_name
                        ));
                    }
                }
            }
        }
    }

    // The catch-all round-trips its payload: a bare string tag when it had no
    // payload, otherwise the single-key object it was read from.
    if swift.unknown_variants {
        let case = unknown_case_name(swift, e);
        result.push_str(&format!("        case .{}(let tag, let content):\n", case));
        result.push_str("            if let content {\n");
        result.push_str(
            "                var container = encoder.container(keyedBy: UnknownKeys.self)\n",
        );
        result
            .push_str("                try container.encode(content, forKey: UnknownKeys(tag))\n");
        result.push_str("            } else {\n");
        result.push_str("                var container = encoder.singleValueContainer()\n");
        result.push_str("                try container.encode(tag)\n");
        result.push_str("            }\n");
    }

    result.push_str("        }\n");
    result.push_str("    }\n");
    result.push_str("}\n");

    Ok(result)
}

/// Generate the `Codable` conformance for a `#[serde(untagged)]` enum.
///
/// serde writes each variant's bare payload and decodes by trying the variants
/// in declaration order, keeping the first that matches. A unit variant is
/// `null`, a tuple variant an array of exactly its elements, and a struct
/// variant the object of its `…Data` wrapper struct.
fn generate_untagged_enum_codable(
    swift: &Swift,
    format: Option<&dyn Format>,
    types: &Types,
    e: &Enum,
    generic_scope: Vec<Generic>,
    enum_name: &str,
    silence: &str,
) -> Result<String, Error> {
    let wrapper_arguments = generic_arguments(&generic_scope);
    let mut decode = String::new();
    let mut encode = String::new();

    for (variant_name, variant) in e.variants.iter().filter(|(_, variant)| !variant.skip) {
        let case = swift.naming.convert_enum_case(variant_name);
        match untagged_payload(e, variant_name, variant)? {
            UntaggedPayload::Null => {
                decode.push_str(&format!(
                    "        if let container = try? decoder.singleValueContainer(), container.decodeNil() {{\n            self = .{case}\n            return\n        }}\n"
                ));
                encode.push_str(&format!(
                    "        case .{case}:\n            var container = encoder.singleValueContainer()\n            try container.encodeNil()\n"
                ));
            }
            UntaggedPayload::Value(ty) => {
                let ty = enum_payload_to_swift_type(
                    swift,
                    format,
                    types,
                    variant_name,
                    ty,
                    &generic_scope,
                )?;
                decode.push_str(&format!(
                    "        do {{\n            self = .{case}(try decoder.singleValueContainer().decode({ty}.self))\n            return\n        }} catch {{}}\n"
                ));
                encode.push_str(&format!(
                    "        case .{case}(let value):\n            var container = encoder.singleValueContainer()\n            try container.encode(value)\n"
                ));
            }
            UntaggedPayload::Sequence(elements) if elements.is_empty() => {
                decode.push_str(&format!(
                    "        if let container = try? decoder.unkeyedContainer(), container.isAtEnd {{\n            self = .{case}\n            return\n        }}\n"
                ));
                encode.push_str(&format!(
                    "        case .{case}:\n            _ = encoder.unkeyedContainer()\n"
                ));
            }
            UntaggedPayload::Sequence(elements) => {
                let bindings = (0..elements.len())
                    .map(|index| format!("value{index}"))
                    .collect::<Vec<_>>();
                decode.push_str(
                    "        do {\n            var container = try decoder.unkeyedContainer()\n",
                );
                for (binding, ty) in bindings.iter().zip(&elements) {
                    let ty = datatype_to_swift(swift, format, types, ty, generic_scope.clone())?;
                    decode.push_str(&format!(
                        "            let {binding} = try container.decode({ty}.self)\n"
                    ));
                }
                decode.push_str(&format!(
                    "            if container.isAtEnd {{\n                self = .{case}({})\n                return\n            }}\n        }} catch {{}}\n",
                    bindings.join(", ")
                ));
                encode.push_str(&format!(
                    "        case .{case}({}):\n            var container = encoder.unkeyedContainer()\n",
                    bindings
                        .iter()
                        .map(|binding| format!("let {binding}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                for binding in &bindings {
                    encode.push_str(&format!("            try container.encode({binding})\n"));
                }
            }
            UntaggedPayload::Object => {
                let struct_name = variant_wrapper_name(enum_name, variant_name);
                decode.push_str(&format!(
                    "        do {{\n            self = .{case}(try {struct_name}{wrapper_arguments}(from: decoder))\n            return\n        }} catch {{}}\n"
                ));
                encode.push_str(&format!(
                    "        case .{case}(let data):\n            try data.encode(to: encoder)\n"
                ));
            }
        }
    }

    let mut result = format!(
        "\n// MARK: - {enum_name} Codable Implementation\nextension {enum_name}: Codable {{\n"
    );
    result.push_str(silence);
    result.push_str("    public init(from decoder: Decoder) throws {\n");
    result.push_str(&decode);
    result.push_str(&format!(
        "        throw DecodingError.dataCorrupted(DecodingError.Context(codingPath: decoder.codingPath, debugDescription: \"Data did not match any variant of untagged enum {enum_name}\"))\n"
    ));
    result.push_str("    }\n\n");
    result.push_str(silence);
    result
        .push_str("    public func encode(to encoder: Encoder) throws {\n        switch self {\n");
    result.push_str(&encode);
    result.push_str("        }\n    }\n}\n");
    Ok(result)
}
