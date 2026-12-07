//! Resolution of an operation's types to the schemas they are exported as.
//!
//! An operation names its types, but how a type is exported is a property of the whole collection
//! rather than of the type: a named type becomes a component whose name is disambiguated by module
//! path when two share a name, with generic arguments folded in and then sanitised, while a
//! primitive or an `#[specta(inline)]` type has no component at all and is written out in place.
//!
//! Rather than reproduce any of that — which would be a copy of the JSON Schema exporter's
//! internals, free to drift from them — this asks the exporter directly. A probe type holding one
//! field per resolved type is exported alongside the real ones, and whatever the exporter emits
//! for each field is the answer: a `$ref` for a named type, an inline schema for anything else. The
//! probe is dropped from the components afterwards.
//!
//! An inline body exists only at its use site, so formatting the graph alone never sees it (and
//! `Types::format` only walks declarations). Each non-component operation type is therefore
//! declared as a synthetic named type before the graph is formatted, which applies the caller's
//! field rules to it and lets `PhasesFormat` split it like any declaration. Its rendered body is
//! read back and inlined, and the synthetic declarations are removed from the components again.
//!
//! Resolution is phase-aware: request-side types (bodies and parameters, the shapes the server
//! deserializes) resolve through the deserialize phase, response-side types through the serialize
//! phase. Under [`specta_serde::Format`] the phases are unified and both resolve identically;
//! under [`specta_serde::PhasesFormat`] a type whose phases diverge resolves to its
//! `_Serialize`/`_Deserialize` projection per use — the format is the switch, not a knob here.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use specta::{
    Format, FormatError, Types,
    datatype::{
        DataType, Field, NamedDataType, NamedReference, NamedReferenceType, Reference, Struct,
    },
};
use specta_serde::{Phase, select_phase_datatype};

use crate::{
    Error, OasVersion, SchemaMode,
    operation::Operation,
    transform::{component_name, components},
};

/// A no-op formatter for a graph this module has already formatted.
struct AlreadyFormatted;

impl specta::Format for AlreadyFormatted {
    fn map_types<'a>(
        &'a self,
        types: &'a Types,
    ) -> Result<std::borrow::Cow<'a, Types>, specta::FormatError> {
        Ok(std::borrow::Cow::Borrowed(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<std::borrow::Cow<'a, DataType>, specta::FormatError> {
        Ok(std::borrow::Cow::Borrowed(dt))
    }
}

/// Preferred name of the probe definition. It is only a hint: the resolver
/// avoids the names the graph already exports and picks another one if needed.
const PROBE: &str = "__specta_openapi_probe";

/// What an operation's types are exported as, per side: a `$ref` to a component, or a schema in
/// place — whichever the exporter emitted. Keyed by the type as the operation declared it; the
/// phase projection is internal.
pub(crate) struct Resolved {
    request: HashMap<DataType, Value>,
    response: HashMap<DataType, Value>,
}

impl Resolved {
    pub(crate) fn request(&self, dt: &DataType) -> Option<&Value> {
        self.request.get(dt)
    }

    pub(crate) fn response(&self, dt: &DataType) -> Option<&Value> {
        self.response.get(dt)
    }
}

/// Exports `types`, and resolves every type referenced by `operations` per side.
///
/// Returns the components with the probe and its synthetic declarations removed, so the caller
/// exports exactly what it would have without them.
pub(crate) fn resolve(
    types: &Types,
    operations: &[Operation],
    format: impl Format,
    mode: SchemaMode,
    version: OasVersion,
) -> Result<(BTreeMap<String, Value>, Resolved), Error> {
    // The types each side references, as the operation declared them.
    let request_types = operation_types(operations, types, Operation::request_types)?;
    let response_types = operation_types(operations, types, Operation::response_types)?;

    // `Types::format` only walks declarations, so an inline body has to be
    // declared before formatting for the formatter to see it. The declarations
    // are dropped from the components again below.
    let mut probe_types = types.clone();
    let mut names = visible_names(types);
    let mut synthetic = HashMap::<DataType, NamedReference>::new();
    let mut temporary_context = HashMap::<NamedReference, OperationContext>::new();
    for (dt, operation, type_name) in request_types.iter().chain(&response_types) {
        if is_component_datatype(dt) || synthetic.contains_key(dt) {
            continue;
        }
        let name = unique_name(&mut names, "type");
        let mut ndt = NamedDataType::new(name);
        ndt.ty = Some(declared_body(dt));
        let reference = probe_types.declare(ndt);
        temporary_context
            .entry(reference.clone())
            .or_insert_with(|| OperationContext {
                method: crate::paths::method_key(operation.method).to_uppercase(),
                path: operation.path.to_string(),
                type_name,
            });
        synthetic.insert(dt.clone(), reference);
    }

    let mapped = probe_types
        .format(&format)
        .map_err(|err| operation_format_error(err, &temporary_context, &probe_types))?;

    // (declared type, datatype to render) per side.
    let mut request = Vec::new();
    let mut response = Vec::new();
    let mut probe_fields: Vec<DataType> = Vec::new();
    for (phase, originals, side) in [
        (Phase::Deserialize, &request_types, &mut request),
        (Phase::Serialize, &response_types, &mut response),
    ] {
        for (original, _, _) in originals {
            let field = phase_datatype(original, &synthetic, &mapped, phase)?;
            if !probe_fields.contains(&field) {
                probe_fields.push(field.clone());
            }
            side.push((original.clone(), field));
        }
    }

    if probe_fields.is_empty() {
        let mut components = components(&mapped, AlreadyFormatted, mode, version)?;
        remove_synthetic_components(&mut components, &synthetic, &mapped);
        return Ok((
            components,
            Resolved {
                request: HashMap::new(),
                response: HashMap::new(),
            },
        ));
    }

    // The probe renders every resolved datatype once; the same formatted graph
    // names its components, so a `$ref` and its definition always agree.
    let mut render_types = mapped.clone();
    let mut probe = Struct::named();
    for (index, dt) in probe_fields.iter().enumerate() {
        probe = probe.field(field_name(index), Field::new(dt.clone()));
    }
    let probe_name = unique_name(&mut names, "probe");
    let mut ndt = NamedDataType::new(probe_name.clone());
    ndt.ty = Some(probe.build());
    render_types.declare(ndt);

    let mut components = components(&render_types, AlreadyFormatted, mode, version)?;
    let Some(probe) = components.remove(&component_name(&probe_name)) else {
        return Err(Error::UnresolvedOperationTypes);
    };

    let schema_for = |selected: &DataType| -> Result<Value, Error> {
        let index = probe_fields
            .iter()
            .position(|candidate| candidate == selected)
            .ok_or(Error::UnresolvedOperationTypes)?;
        probe
            .get("properties")
            .and_then(|properties| properties.get(field_name(index)))
            .cloned()
            .ok_or(Error::UnresolvedOperationTypes)
    };

    let mut resolved = Resolved {
        request: HashMap::new(),
        response: HashMap::new(),
    };
    for (original, selected) in request {
        resolved.request.insert(original, schema_for(&selected)?);
    }
    for (original, selected) in response {
        resolved.response.insert(original, schema_for(&selected)?);
    }

    remove_synthetic_components(&mut components, &synthetic, &mapped);

    Ok((components, resolved))
}

/// The deduplicated datatypes one side references, with the operation that
/// first named each.
fn operation_types<'a, I>(
    operations: &'a [Operation],
    types: &Types,
    side: impl Fn(&'a Operation) -> I,
) -> Result<Vec<(DataType, &'a Operation, &'static str)>, Error>
where
    I: Iterator<Item = (&'a DataType, &'static str)>,
{
    let mut output = Vec::new();
    for operation in operations {
        for (dt, type_name) in side(operation) {
            // A named type is exported as a component, so it has to be in the
            // collection being exported. Anything else is written in place and
            // needs no registration.
            if let DataType::Reference(Reference::Named(reference)) = dt
                && is_component(reference)
                && types.get(reference).is_none()
            {
                return Err(Error::UnregisteredOperationType {
                    type_name: type_name.to_string(),
                });
            }
            if !output.iter().any(|(candidate, _, _)| candidate == dt) {
                output.push((dt.clone(), operation, type_name));
            }
        }
    }
    Ok(output)
}

/// Whether the context names a declaration path rather than one that merely
/// starts with it.
fn is_named_in(message: &str, path: &str) -> bool {
    message.contains(&format!("{path}.")) || message.contains(&format!("{path}:"))
}

/// The operation a temporary declaration was built for.
struct OperationContext {
    method: String,
    path: String,
    type_name: &'static str,
}

/// Names the operation instead of the temporary declaration when a format
/// fails inside an inline body.
fn operation_format_error(
    err: FormatError,
    temporary: &HashMap<NamedReference, OperationContext>,
    types: &Types,
) -> Error {
    let message = err.to_string();
    for (reference, context) in temporary {
        let Some(ndt) = types.get(reference) else {
            continue;
        };
        let path = if ndt.module_path.is_empty() {
            ndt.name.to_string()
        } else {
            format!("{}::{}", ndt.module_path, ndt.name)
        };
        // The walk names the declaration by its module path; fall back to the
        // bare name in case a format renamed it before failing. A declaration
        // is always followed by a segment separator in the context.
        let named = is_named_in(&message, &path).then_some(path.as_str());
        let named =
            named.or_else(|| is_named_in(&message, ndt.name.as_ref()).then_some(ndt.name.as_ref()));
        if let Some(named) = named {
            return Error::OperationFormat {
                method: context.method.clone(),
                path: context.path.clone(),
                message: message.replace(named, context.type_name),
            };
        }
    }
    Error::Format(err)
}

/// The datatype that renders `original` for `phase`.
fn phase_datatype(
    original: &DataType,
    synthetic: &HashMap<DataType, NamedReference>,
    types: &Types,
    phase: Phase,
) -> Result<DataType, Error> {
    let Some(reference) = synthetic.get(original) else {
        return Ok(select_phase_datatype(original, types, phase));
    };

    // The synthetic declaration was formatted with the rest of the graph, and
    // `PhasesFormat` may have split it. Select the declaration (or the phase
    // half the split generated) and inline its body, because the original had
    // no component to reference.
    let selected = select_phase_datatype(
        &DataType::Reference(Reference::Named(reference.clone())),
        types,
        phase,
    );
    match &selected {
        DataType::Reference(Reference::Named(reference)) => types
            .get(reference)
            .and_then(|ndt| ndt.ty.clone())
            .ok_or(Error::UnresolvedOperationTypes),
        _ => Ok(selected),
    }
}

/// The body of an operation type, which a synthetic declaration carries.
fn declared_body(dt: &DataType) -> DataType {
    let mut body = match dt {
        DataType::Reference(Reference::Named(reference)) => match &reference.inner {
            NamedReferenceType::Inline { dt, .. } => (**dt).clone(),
            _ => dt.clone(),
        },
        dt => dt.clone(),
    };

    // A container rename names a declaration, and an inline body has no name
    // of its own: keeping it would rename the temporary declaration built from
    // the body, colliding with (and renaming) the component it matches.
    let attributes = match &mut body {
        DataType::Struct(strct) => &mut strct.attributes,
        DataType::Enum(enm) => &mut enm.attributes,
        _ => return body,
    };
    attributes.remove("serde:container:rename_serialize");
    attributes.remove("serde:container:rename_deserialize");

    body
}

/// Whether a named reference is exported as a component of its own.
///
/// `#[specta(inline)]` and recursive-inline references are written out at the use site instead, so
/// they never become one.
fn is_component(reference: &NamedReference) -> bool {
    matches!(
        reference.inner,
        specta::datatype::NamedReferenceType::Reference { .. }
    )
}

fn is_component_datatype(dt: &DataType) -> bool {
    matches!(dt, DataType::Reference(Reference::Named(reference)) if is_component(reference))
}

/// The names the graph can export, so a generated declaration cannot take one.
///
/// Container renames are read from the declaration and from a struct or enum
/// body, matching `specta_serde`'s lookup, and the phase suffixes a split
/// generates are reserved too.
fn visible_names(types: &Types) -> HashSet<String> {
    let mut names = HashSet::new();
    for ndt in types.iter_sorted() {
        let attributes = match &ndt.ty {
            Some(DataType::Struct(strct)) => &strct.attributes,
            Some(DataType::Enum(enm)) => &enm.attributes,
            _ => &ndt.attributes,
        };
        let mut visible = vec![ndt.name.to_string()];
        for key in [
            "serde:container:rename_serialize",
            "serde:container:rename_deserialize",
        ] {
            if let Some(name) = attributes.get_as::<String>(key) {
                visible.push(name.clone());
            }
        }
        for name in visible {
            names.insert(format!("{name}_Serialize"));
            names.insert(format!("{name}_Deserialize"));
            names.insert(name);
        }
    }
    names
}

/// A name no visible declaration uses, reserved in `names`.
///
/// The phase names a `PhasesFormat` split derives from it are reserved with it,
/// so a later declaration (or a user's type) cannot take one.
fn unique_name(names: &mut HashSet<String>, kind: &str) -> String {
    let base = match kind {
        "probe" => PROBE.to_string(),
        _ => format!("{PROBE}_type"),
    };
    // The temporary declarations are declarations too: a later split renames
    // their halves to `{name}_Serialize` and `{name}_Deserialize`.
    let is_free = |names: &HashSet<String>, name: &str| {
        ["", "_Serialize", "_Deserialize"]
            .iter()
            .all(|suffix| !names.contains(&format!("{name}{suffix}")))
    };
    let reserve = |names: &mut HashSet<String>, name: &str| {
        for suffix in ["", "_Serialize", "_Deserialize"] {
            names.insert(format!("{name}{suffix}"));
        }
    };

    let mut index = 0;
    loop {
        let name = if index == 0 {
            base.clone()
        } else {
            format!("{base}_{}", index - 1)
        };
        if is_free(names, &name) {
            reserve(names, &name);
            return name;
        }
        index += 1;
    }
}

/// Removes the declarations that only existed for the formatter, and the phase
/// halves a split generated for them.
fn remove_synthetic_components(
    components: &mut BTreeMap<String, Value>,
    synthetic: &HashMap<DataType, NamedReference>,
    types: &Types,
) {
    for reference in synthetic.values() {
        let Some(ndt) = types.get(reference) else {
            continue;
        };
        let name = ndt.name.as_ref();
        components.remove(&component_name(name));
        for suffix in ["_Serialize", "_Deserialize"] {
            components.remove(&component_name(&format!("{name}{suffix}")));
        }
    }
}

fn field_name(index: usize) -> String {
    format!("op_{index}")
}
