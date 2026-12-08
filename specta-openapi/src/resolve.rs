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
//! Each one is named for the body's Rust type, so a formatting error names the type the user
//! declared instead of an internal name.
//!
//! A body read back from a temporary declaration is anonymous, so an inline reference is rebuilt
//! around its formatted body: the reference carries the type's identity, and that is what the
//! exporter matches `format` annotations on. Without it a top-level `Uuid` or `DateTime` would
//! render as a bare string while the same type gets `uuid`/`date-time` as a component field.
//!
//! The identity's declaration has to be in the graph the probe renders against, and an inline
//! type's declaration is only registered where a use site resolves it: the exported collection may
//! never mention `uuid::Uuid`. Each operation type therefore carries the collection that resolved
//! it, and a copy of the formatted graph is extended with those declarations for the probe. Only
//! declarations without a body are imported, and those are never definitions, so the returned
//! components are still exactly the user's: they are rendered from the graph without the captured
//! declarations, and a body-less identity may share a name with an exported component.
//!
//! Resolution is phase-aware: request-side types (bodies and parameters, the shapes the server
//! deserializes) resolve through the deserialize phase, response-side types through the serialize
//! phase. Under [`specta_serde::Format`] the phases are unified and both resolve identically;
//! under [`specta_serde::PhasesFormat`] a type whose phases diverge resolves to its
//! `_Serialize`/`_Deserialize` projection per use — the format is the switch, not a knob here.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use specta::{
    Format, Types,
    datatype::{
        DataType, Field, Fields, NamedDataType, NamedReference, NamedReferenceType, Reference,
        Struct,
    },
};
use specta_serde::{Phase, select_phase_datatype};

use crate::{
    Error, OasVersion, SchemaMode,
    operation::{Body, Operation},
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
    // The bodies each side references, as the operation declared them.
    let request_bodies = operation_bodies(operations, types, Operation::request_bodies)?;
    let response_bodies = operation_bodies(operations, types, Operation::response_bodies)?;

    // The names the rendered components will use, so a temporary cannot take
    // one. They are read from the formatted graph rather than the input: a
    // format's `map_types` can rename a declaration, and the renamed name is
    // what the components are keyed by. Reserving the input names lets a
    // temporary take a name a rename produced, which makes the exporter
    // module-qualify both: the user's component is renamed, and the temporary
    // is no longer matched by `remove_synthetic_components` (or, when the
    // renamed declaration has an empty module path, it keeps the unqualified
    // key and is deleted as if it were the temporary).
    let mut mapped = types.format(&format)?;
    let mut names = visible_names(&mapped);

    // `Types::format` only walks declarations, so an inline body has to be
    // declared before formatting for the formatter to see it. The declarations
    // are dropped from the components again below.
    let mut probe_types = types.clone();
    let mut synthetic = HashMap::<DataType, NamedReference>::new();
    for body in request_bodies.iter().chain(&response_bodies) {
        if is_component_datatype(&body.dt) || synthetic.contains_key(&body.dt) {
            continue;
        }
        // Naming the temporary for the body's Rust type is what makes a
        // formatter failure name the type the user declared.
        let (module, base) = temporary_name(body.type_name);
        let name = unique_name(&mut names, &base);
        let mut ndt = NamedDataType::new(name);
        ndt.module_path = module.into();
        ndt.ty = Some(declared_body(&body.dt));
        let reference = probe_types.declare(ndt);
        synthetic.insert(body.dt.clone(), reference);
    }

    // A graph with nothing inline still has to be formatted once, and the
    // names above already describe that result.
    if !synthetic.is_empty() {
        mapped = probe_types.format(&format)?;
    }

    // (declared type, datatype to render) per side.
    let mut request = Vec::new();
    let mut response = Vec::new();
    let mut probe_fields: Vec<DataType> = Vec::new();
    for (phase, originals, side) in [
        (Phase::Deserialize, &request_bodies, &mut request),
        (Phase::Serialize, &response_bodies, &mut response),
    ] {
        for body in originals {
            let field = phase_datatype(&body.dt, &synthetic, &mapped, phase)?;
            if !probe_fields.contains(&field) {
                probe_fields.push(field.clone());
            }
            side.push((body.dt.clone(), field));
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
    //
    // An inline type's identity declaration (a built-in's `Uuid`, say) is only
    // registered where a use site resolves it, so the exported graph may not
    // have one. The operation captured the collection that does, and extending
    // a copy of the formatted graph with it lets the exporter look the identity
    // up and annotate the use site with its `format`. Only declarations
    // without a body are imported (a body would export a component the user
    // never registered), and the exporter does not count body-less declarations
    // when qualifying duplicate names, so importing an identity cannot rename a
    // user component. The imported declarations are never rendered as
    // components: `mapped`, not this graph, is what the returned components
    // come from.
    let mut render_types = mapped.clone();
    let mut imported = false;
    for body in request_bodies.iter().chain(&response_bodies) {
        if is_component_datatype(&body.dt) {
            continue;
        }
        // A capture that declared nothing (a primitive, say) has no identity to
        // import.
        let Some(captured) = body.types.as_deref() else {
            continue;
        };
        if !mergeable(&body.dt, captured, types) {
            continue;
        }
        // Only a capture that adds a declaration is worth a merge. One the
        // exported graph already has adds nothing, and extending with it would
        // enable the second render below for no change in the probe.
        if adds_declarations(captured, &render_types) {
            render_types.extend(captured);
            imported = true;
        }
    }

    let mut probe = Struct::named();
    for (index, dt) in probe_fields.iter().enumerate() {
        probe = probe.field(field_name(index), Field::new(dt.clone()));
    }
    let probe_name = unique_name(&mut names, PROBE);
    let mut ndt = NamedDataType::new(probe_name.clone());
    ndt.ty = Some(probe.build());
    render_types.declare(ndt);

    let mut probe_components = components(&render_types, AlreadyFormatted, mode, version)?;
    let Some(probe) = probe_components.remove(&component_name(&probe_name)) else {
        return Err(Error::UnresolvedOperationTypes);
    };
    let mut components = if imported {
        // The probe's graph is only a lookup aid: what the user's collection
        // exports is rendered from the graph without the captured declarations.
        components(&mapped, AlreadyFormatted, mode, version)?
    } else {
        probe_components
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

/// The deduplicated bodies one side references.
fn operation_bodies<'a, I>(
    operations: &'a [Operation],
    types: &Types,
    side: impl Fn(&'a Operation) -> I,
) -> Result<Vec<&'a Body>, Error>
where
    I: Iterator<Item = &'a Body>,
{
    let mut output: Vec<&Body> = Vec::new();
    for operation in operations {
        for body in side(operation) {
            // A named type is exported as a component, so it has to be in the
            // collection being exported. Anything else is written in place and
            // needs no registration.
            if let DataType::Reference(Reference::Named(reference)) = &body.dt
                && is_component(reference)
                && types.get(reference).is_none()
            {
                return Err(Error::UnregisteredOperationType {
                    type_name: body.type_name.to_string(),
                });
            }
            if !output.iter().any(|candidate| candidate.dt == body.dt) {
                output.push(body);
            }
        }
    }
    Ok(output)
}

/// Whether a body's captured collection can join the probe's graph.
///
/// A declaration the exported collection already has is redundant there. Any
/// other declaration must be an identity only (no body), or importing it would
/// export a component the user never registered; that also keeps a nested named
/// type the user did not register failing as a dangling reference instead of
/// silently gaining a component. A plain `$ref` to a declaration the exported
/// collection lacks stays dangling for the same reason, even when that
/// declaration has no body.
///
/// Identity declarations may share a name with an exported component: the
/// exporter does not count a declaration without a body when it qualifies
/// duplicate names, because it never becomes a definition.
fn mergeable(dt: &DataType, captured: &Types, types: &Types) -> bool {
    captured
        .iter_references()
        .all(|(reference, ndt)| types.get(&reference).is_some() || ndt.ty.is_none())
        && !plain_references(dt)
            .iter()
            .any(|reference| types.get(reference).is_none())
}

/// Every declaration `dt` refers to with a plain `$ref` rather than inlining.
fn plain_references(dt: &DataType) -> HashSet<NamedReference> {
    fn fields(fields: &Fields, out: &mut HashSet<NamedReference>) {
        match fields {
            Fields::Unit => {}
            Fields::Unnamed(fields) => fields.fields.iter().for_each(|field| {
                if let Some(ty) = &field.ty {
                    walk(ty, out);
                }
            }),
            Fields::Named(fields) => fields.fields.iter().for_each(|(_, field)| {
                if let Some(ty) = &field.ty {
                    walk(ty, out);
                }
            }),
        }
    }

    fn walk(dt: &DataType, out: &mut HashSet<NamedReference>) {
        match dt {
            DataType::Struct(strct) => fields(&strct.fields, out),
            DataType::Enum(enm) => enm
                .variants
                .iter()
                .for_each(|(_, variant)| fields(&variant.fields, out)),
            DataType::Tuple(tuple) => tuple.elements.iter().for_each(|dt| walk(dt, out)),
            DataType::List(list) => walk(&list.ty, out),
            DataType::Map(map) => {
                walk(map.key_ty(), out);
                walk(map.value_ty(), out);
            }
            DataType::Intersection(parts) => parts.iter().for_each(|dt| walk(dt, out)),
            DataType::Nullable(inner) => walk(inner, out),
            DataType::Reference(Reference::Named(reference)) => match &reference.inner {
                NamedReferenceType::Inline { dt, .. } => walk(dt, out),
                NamedReferenceType::Reference { generics, .. } => {
                    // Equality includes the use site, so normalise to the
                    // declaration alone, matching `Types::iter_references`.
                    out.insert(reference.with_generics(Vec::new()));
                    generics.iter().for_each(|(_, dt)| walk(dt, out));
                }
                _ => {}
            },
            DataType::Reference(Reference::Opaque(_))
            | DataType::Primitive(_)
            | DataType::Generic(_) => {}
        }
    }

    let mut out = HashSet::new();
    walk(dt, &mut out);
    out
}

/// Whether `captured` holds a declaration the render graph does not have yet.
///
/// A capture with nothing new — an empty one, or one whose declarations the
/// exported collection already has — extends the render graph without changing
/// anything, so importing it would only enable the second components render.
fn adds_declarations(captured: &Types, render: &Types) -> bool {
    captured
        .iter_references()
        .any(|(reference, _)| render.get(&reference).is_none())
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
    let body = match &selected {
        DataType::Reference(Reference::Named(reference)) => types
            .get(reference)
            .and_then(|ndt| ndt.ty.clone())
            .ok_or(Error::UnresolvedOperationTypes)?,
        _ => selected,
    };

    // A temporary declaration carries the body alone, so the body loses the
    // identity the exporter annotates formats from: a `Uuid` or `DateTime`
    // body is a bare `str`, which renders without the `format` its fields get.
    // The operation declared an inline reference that still names the type, so
    // put the formatted body back under it.
    let DataType::Reference(Reference::Named(reference)) = original else {
        return Ok(body);
    };
    let mut reference = reference.clone();
    let NamedReferenceType::Inline { dt, .. } = &mut reference.inner else {
        return Ok(body);
    };
    **dt = body;
    Ok(DataType::Reference(Reference::Named(reference)))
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

/// The names a formatted graph can export, so a generated declaration cannot
/// take one.
///
/// Container renames and phase splits have already been applied, so this is
/// the names the components will be keyed by. The phase suffixes a split
/// generates are reserved too, because a temporary declaration is formatted
/// with the same formatter and may be split the same way.
fn visible_names(types: &Types) -> HashSet<String> {
    types
        .iter_sorted()
        .flat_map(|ndt| {
            // Components are keyed by a sanitised name, so two declarations can
            // collide even when their Rust names differ ("my-type" and
            // "my_type"). Reserve the keys the exporter will actually use.
            let name = component_name(&ndt.name);
            [
                name.clone(),
                format!("{name}_Serialize"),
                format!("{name}_Deserialize"),
            ]
        })
        .collect()
}

/// A name no visible declaration uses, reserved in `names`.
///
/// The base is used as is, then with a `_1`, `_2`, ... suffix. The phase names
/// a `PhasesFormat` split derives from it are reserved with it, so a later
/// declaration (or a user's type) cannot take one.
fn unique_name(names: &mut HashSet<String>, base: &str) -> String {
    // Compare and reserve the component key, not the raw name: `component_name`
    // maps different Rust names to one key ("my-type" and "my_type").
    let keys = |name: &str| {
        ["", "_Serialize", "_Deserialize"].map(|suffix| component_name(&format!("{name}{suffix}")))
    };

    let mut index = 0;
    loop {
        let raw = if index == 0 {
            base.to_string()
        } else {
            format!("{base}_{index}")
        };
        let name = component_name(&raw);
        let candidate = keys(&name);
        if candidate.iter().all(|key| !names.contains(key)) {
            names.extend(candidate);
            return name;
        }
        index += 1;
    }
}

/// The module path and declaration name a temporary takes from the body's Rust
/// type name.
///
/// Generic arguments are dropped first: they can contain `::` (`Vec<foo::Bar>`)
/// and are not part of the declaration's name. The last path segment is the
/// name (`Wrapper` for `module::Wrapper<u8>`) and everything before it is the
/// module; a type with no path keeps its name and an empty module (`bool`, or
/// `Vec` once its arguments are dropped). A name that is not an identifier — a
/// tuple, reference or array — has its other characters replaced with `_` so it
/// remains a valid component name.
fn temporary_name(type_name: &str) -> (String, String) {
    let path = type_name.split('<').next().unwrap_or(type_name).trim();
    let (module, name) = match path.rsplit_once("::") {
        Some((module, name)) => (module.to_owned(), name),
        None => (String::new(), path),
    };

    let mut name = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if name.is_empty() || name.starts_with(|character: char| character.is_ascii_digit()) {
        name.insert_str(0, "Type");
    }

    (module, name)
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

#[cfg(test)]
mod tests {
    use specta::datatype::Primitive;

    use super::*;

    fn declare(types: &mut Types, name: &'static str) -> NamedReference {
        let mut ndt = NamedDataType::new(name);
        ndt.ty = Some(DataType::Primitive(Primitive::str));
        types.declare(ndt)
    }

    /// The second components render is only worth it when the merge imports a
    /// declaration the formatted graph does not already have.
    #[test]
    fn a_capture_imports_only_declarations_the_render_graph_lacks() {
        // A primitive is a datatype, not a declaration, so resolving one
        // captures an empty collection. This is the `u32` path-parameter case.
        let mut primitive = Types::default();
        <u32 as specta::Type>::definition(&mut primitive);
        assert!(primitive.is_empty());
        assert!(!adds_declarations(&primitive, &Types::default()));

        // A capture whose declarations the render graph already has adds nothing.
        let mut exported = Types::default();
        declare(&mut exported, "Shared");
        assert!(!adds_declarations(&exported.clone(), &exported));

        // A declaration only the capture has is what a merge must be for.
        let mut captured = exported.clone();
        declare(&mut captured, "OnlyCaptured");
        assert!(adds_declarations(&captured, &exported));
    }
}
