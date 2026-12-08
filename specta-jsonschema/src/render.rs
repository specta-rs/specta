use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashSet},
};

use serde_json::{Map, Number, Value};
use specta::{
    Types,
    datatype::{
        DataType, Deprecated, Enum, Field, Fields, Generic, List, Map as SpectaMap, NamedDataType,
        NamedReference, NamedReferenceType, Primitive, Reference, Struct, Tuple, Variant,
    },
};

use crate::{Error, SchemaVersion};

const INLINE_RECURSION_LIMIT: usize = 128;

type Generics = BTreeMap<Cow<'static, str>, DataType>;

#[derive(Clone, PartialEq)]
struct DefinitionSource {
    identity: *const NamedDataType,
    type_path: String,
    file: &'static str,
    line: u32,
    column: u32,
    generics: Generics,
}

impl DefinitionSource {
    fn is_same_type_as(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}

/// A definition reserved by `ensure_definition` and rendered by the stack driver.
///
/// Bodies are rendered from an explicit stack rather than at the referencing
/// site: a long chain of references would otherwise nest one Rust stack frame
/// per link. The body is kept here so the driver never has to look it up again.
struct DefinitionJob<'a> {
    ndt: &'a NamedDataType,
    ty: &'a DataType,
    key: String,
    generics: Generics,
    /// The reference's path, used for the body's errors.
    path: String,
    /// The entry in `Renderer::definition_frames` this definition was found under.
    frame: usize,
}

/// A reserved definition key whose source still has to be checked.
///
/// The key is reserved at the reference site so `$ref`s and deduplication see
/// it immediately, but the duplicate-key check runs on the render stack: the
/// recursive renderer registered an earlier sibling's source only after that
/// sibling's whole subtree had rendered.
struct DefinitionCheck {
    key: String,
    source: DefinitionSource,
    /// The declaration has no body, so its empty definition is inserted when
    /// the check runs.
    empty: bool,
}

/// One item of the render stack.
enum Pending<'a> {
    /// A definition body to render.
    Body(DefinitionJob<'a>),
    /// A reserved definition's source registration and duplicate check.
    Check(DefinitionCheck),
    /// An error found after the bodies below it were queued.
    ///
    /// Those bodies were reached before the failing node by the old recursion,
    /// so their errors are reported first.
    Error(Error),
}

/// A definition that can contain references, and the definition it was found
/// under.
///
/// The chain replaces the old render stack for `ExpandingRecursiveGeneric`:
/// it records which declarations a reference is nested inside.
struct DefinitionFrame {
    source: DefinitionSource,
    parent: Option<usize>,
}

pub(crate) struct Renderer<'a> {
    schema_version: SchemaVersion,
    types: &'a Types,
    definitions: Map<String, Value>,
    definition_sources: BTreeMap<String, DefinitionSource>,
    pending: Vec<Pending<'a>>,
    queued_keys: HashSet<String>,
    definition_frames: Vec<DefinitionFrame>,
    current_frame: Option<usize>,
    name_counts: BTreeMap<Cow<'static, str>, usize>,
    allow_additional_properties: bool,
    number_formats: bool,
    string_formats: bool,
}

impl<'a> Renderer<'a> {
    pub(crate) fn new(
        schema_version: SchemaVersion,
        types: &'a Types,
        allow_additional_properties: bool,
        number_formats: bool,
        string_formats: bool,
    ) -> Self {
        let targets = definition_targets(types);
        let mut name_counts = BTreeMap::new();
        for (reference, ndt) in types.iter_references() {
            // Only declarations that can become definitions take part in
            // duplicate-name qualification: one with a body, or a body-less one
            // a plain `$ref` points at. A declaration that is only inlined never
            // defines anything, so counting it would qualify a same-named
            // component for nothing. Exporters that resolve a type against
            // another collection add inline identities on that basis.
            if ndt.ty.is_some() || targets.contains(&reference) {
                *name_counts.entry(ndt.name.clone()).or_default() += 1;
            }
        }

        Self {
            schema_version,
            types,
            definitions: Map::new(),
            definition_sources: BTreeMap::new(),
            pending: Vec::new(),
            queued_keys: HashSet::new(),
            definition_frames: Vec::new(),
            current_frame: None,
            name_counts,
            allow_additional_properties,
            number_formats,
            string_formats,
        }
    }

    pub(crate) fn render_definitions(
        mut self,
        roots: &[DataType],
    ) -> Result<(Map<String, Value>, Vec<Value>), Error> {
        let types = self.types;
        let mut rendered_roots = Vec::with_capacity(roots.len());
        for root in roots {
            let start = self.pending.len();
            let rendered = self.render_datatype(root, &Generics::new(), "registered root", 0);
            self.pending[start..].reverse();
            match rendered {
                Ok(value) => {
                    // Finish the definitions this root reached before the next
                    // one, as the recursive render did.
                    self.drain_pending()?;
                    rendered_roots.push(value);
                }
                Err(err) => {
                    // The definitions below were reached before the failing
                    // node, so their errors win; otherwise report this one.
                    self.drain_pending()?;
                    return Err(err);
                }
            }
        }

        for ndt in types.iter_sorted() {
            if ndt.ty.is_none() {
                continue;
            }

            let generics = default_generics(ndt);
            // JSON Schema has no generic declarations. Concrete instantiations
            // are materialized while rendering references and registered roots.
            if generics.len() != ndt.generics.len() {
                continue;
            }
            let key = self.definition_key(ndt, &generics);
            let path = format!("{}.{}", self.schema_version.definitions_key(), key);
            self.ensure_definition(ndt, key, generics, &path)?;
            // Finish this declaration and everything it references before the
            // next declaration.
            self.drain_pending()?;
        }

        Ok((self.definitions, rendered_roots))
    }

    /// Reserves `key`, queues its source check, and pushes its definition onto
    /// the render stack.
    ///
    /// The referencing site only needs the key: rendering the body here would
    /// nest one Rust stack frame per reference link, and resetting the inline
    /// depth per definition also hid those links from the recursion limit. The
    /// source check is queued rather than run here so a duplicate is reported
    /// at the depth-first position the recursive renderer checked it.
    fn ensure_definition(
        &mut self,
        ndt: &'a NamedDataType,
        key: String,
        generics: Generics,
        path: &str,
    ) -> Result<(), Error> {
        let source = DefinitionSource {
            identity: std::ptr::from_ref(ndt),
            type_path: rust_type_path(ndt),
            file: ndt.location.file(),
            line: ndt.location.line(),
            column: ndt.location.column(),
            generics: generics.clone(),
        };
        if self.definitions.contains_key(&key) || self.queued_keys.contains(&key) {
            // A repeat reference still checks its source, at this reference's
            // depth-first position.
            self.pending.push(Pending::Check(DefinitionCheck {
                key,
                source,
                empty: false,
            }));
            return Ok(());
        }

        // The frames are the definitions this reference is nested inside: the
        // chain the old render stack held. A recursive instantiation whose
        // generic arguments keep growing would push definitions forever.
        let mut same_type_count = 0;
        let mut maximum_complexity = 0;
        let mut parent = self.current_frame;
        while let Some(index) = parent {
            let frame = &self.definition_frames[index];
            if frame.source.is_same_type_as(&source) {
                same_type_count += 1;
                maximum_complexity =
                    maximum_complexity.max(generic_complexity(&frame.source.generics));
            }
            parent = frame.parent;
        }
        if same_type_count >= 2 && generic_complexity(&source.generics) > maximum_complexity {
            return Err(Error::ExpandingRecursiveGeneric {
                path: path.to_string(),
                type_path: source.type_path,
            });
        }

        self.queued_keys.insert(key.clone());
        self.pending.push(Pending::Check(DefinitionCheck {
            key: key.clone(),
            source: source.clone(),
            empty: ndt.ty.is_none(),
        }));

        let Some(ty) = ndt.ty.as_ref() else {
            return Ok(());
        };

        let frame = self.definition_frames.len();
        self.definition_frames.push(DefinitionFrame {
            source,
            parent: self.current_frame,
        });
        self.pending.push(Pending::Body(DefinitionJob {
            ndt,
            ty,
            key,
            generics,
            path: path.to_string(),
            frame,
        }));
        Ok(())
    }

    /// Registers a definition's source in depth-first order and reports a key
    /// collision with the source registered before it.
    fn check_definition(&mut self, check: DefinitionCheck) -> Result<(), Error> {
        if let Some(first) = self.definition_sources.get(&check.key) {
            if first != &check.source {
                return Err(Error::DuplicateDefinitionName {
                    key: check.key,
                    first: first.type_path.clone(),
                    second: check.source.type_path,
                });
            }
        } else {
            self.definition_sources
                .insert(check.key.clone(), check.source);
        }

        if check.empty {
            self.definitions
                .insert(check.key.clone(), Value::Object(Map::new()));
            self.queued_keys.remove(&check.key);
        }
        Ok(())
    }

    /// Renders the queued definitions depth-first, without recursing per link.
    ///
    /// A body's own error is pushed below the bodies it queued, so a reference
    /// reached before the failing node reports first, exactly as it did when the
    /// render was recursive.
    fn drain_pending(&mut self) -> Result<(), Error> {
        while let Some(item) = self.pending.pop() {
            match item {
                Pending::Error(err) => return Err(err),
                Pending::Check(check) => self.check_definition(check)?,
                Pending::Body(job) => {
                    let outer_frame = self.current_frame;
                    self.current_frame = Some(job.frame);
                    let start = self.pending.len();
                    let rendered = self.render_datatype(job.ty, &job.generics, &job.path, 0);
                    self.current_frame = outer_frame;
                    self.pending[start..].reverse();

                    match rendered {
                        Ok(mut schema) => {
                            self.apply_metadata(
                                &mut schema,
                                Some(job.ndt.name.as_ref()),
                                &job.ndt.docs,
                                job.ndt.deprecated.as_ref(),
                            );
                            self.definitions.insert(job.key.clone(), schema);
                            self.queued_keys.remove(&job.key);
                        }
                        Err(err) => self.pending.insert(start, Pending::Error(err)),
                    }
                }
            }
        }
        Ok(())
    }

    fn render_datatype(
        &mut self,
        dt: &DataType,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        if depth > INLINE_RECURSION_LIMIT {
            return Err(Error::InlineRecursionLimitExceeded { path: path.into() });
        }

        match dt {
            DataType::Primitive(primitive) => Ok(self.primitive_schema(primitive)),
            DataType::List(list) => self.render_list(list, generics, path, depth),
            DataType::Map(map) => self.render_map(map, generics, path, depth),
            DataType::Struct(strct) => self.render_struct(strct, generics, path, depth),
            DataType::Enum(enm) => self.render_enum(enm, generics, path, depth),
            DataType::Tuple(tuple) => self.render_tuple(tuple, generics, path, depth),
            DataType::Nullable(inner) => Ok(object([(
                "anyOf",
                Value::Array(vec![
                    self.render_datatype(inner, generics, path, depth + 1)?,
                    object([("type", string("null"))]),
                ]),
            )])),
            DataType::Intersection(types) => self.render_intersection(types, generics, path, depth),
            DataType::Generic(generic) => match generics.get(generic.name()) {
                Some(ty) if ty != dt => self.render_datatype(ty, generics, path, depth + 1),
                _ => Ok(Value::Object(Map::new())),
            },
            DataType::Reference(reference) => {
                self.render_reference(reference, generics, path, depth)
            }
        }
    }

    fn render_intersection(
        &mut self,
        types: &[DataType],
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        if types.is_empty() {
            return Ok(Value::Object(Map::new()));
        }

        let parts = types
            .iter()
            .map(|ty| self.render_datatype_for_intersection(ty, generics, path, depth + 1))
            .collect::<Result<Vec<_>, _>>()?;

        let deny =
            !self.allow_additional_properties || self.intersection_denies_unknown_fields(types);
        if let Some(schema) = merge_object_intersection(&parts, deny) {
            return Ok(schema);
        }

        let mut schema = Map::new();
        schema.insert("allOf".to_string(), Value::Array(parts));
        if deny {
            if self.schema_version.supports_unevaluated_properties() {
                schema.insert("unevaluatedProperties".to_string(), Value::Bool(false));
            } else {
                let mut properties = BTreeSet::new();
                let mut saw_object = false;
                if !collect_finite_object_properties(
                    schema
                        .get("allOf")
                        .expect("the intersection parts were just inserted"),
                    &mut properties,
                    &mut saw_object,
                ) {
                    return Err(Error::UnsupportedClosedIntersection {
                        path: path.to_string(),
                    });
                }
                if saw_object {
                    schema.insert(
                        "properties".to_string(),
                        Value::Object(
                            properties
                                .into_iter()
                                .map(|property| (property, Value::Bool(true)))
                                .collect(),
                        ),
                    );
                    schema.insert("additionalProperties".to_string(), Value::Bool(false));
                }
            }
        }

        Ok(Value::Object(schema))
    }

    /// Whether an intersection of object parts must reject undeclared
    /// properties because of an authored `#[serde(deny_unknown_fields)]`.
    ///
    /// Flattening lowers the outer container's attributes onto the base struct
    /// part, so a literal struct carrying the marker closes the merged object.
    /// Serde ignores a flattened inner struct's own `deny_unknown_fields`, and
    /// such parts reach here either as named references or, when their payload
    /// was inlined, with the `flattened_payload` marker — neither closes.
    fn intersection_denies_unknown_fields(&self, types: &[DataType]) -> bool {
        types.iter().any(|ty| match ty {
            DataType::Struct(strct) => {
                !strct
                    .attributes
                    .contains_key("specta_serde:flattened_payload")
                    && strct
                        .attributes
                        .contains_key("serde:container:deny_unknown_fields")
            }
            DataType::Intersection(types) => self.intersection_denies_unknown_fields(types),
            _ => false,
        })
    }

    fn render_datatype_for_intersection(
        &mut self,
        dt: &DataType,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        match dt {
            DataType::Struct(strct) => {
                self.render_fields(&strct.fields, generics, path, depth, false)
            }
            DataType::Reference(Reference::Named(reference)) => match &reference.inner {
                NamedReferenceType::Reference {
                    generics: reference_generics,
                    ..
                } => {
                    let ndt = self
                        .types
                        .get(reference)
                        .ok_or_else(|| Error::dangling(path, format!("{reference:?}")))?;
                    let resolved_generics =
                        self.resolve_generics(ndt, reference_generics, generics);
                    match &ndt.ty {
                        Some(DataType::Struct(strct)) => self.render_fields(
                            &strct.fields,
                            &resolved_generics,
                            path,
                            depth,
                            false,
                        ),
                        _ => self.render_named_reference(reference, generics, path, depth),
                    }
                }
                _ => self.render_named_reference(reference, generics, path, depth),
            },
            _ => self.render_datatype(dt, generics, path, depth),
        }
    }

    fn render_reference(
        &mut self,
        reference: &Reference,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        match reference {
            Reference::Named(reference) => {
                self.render_named_reference(reference, generics, path, depth)
            }
            Reference::Opaque(reference) => Err(Error::UnsupportedOpaqueReference {
                path: path.into(),
                reference: reference.clone(),
            }),
        }
    }

    fn render_named_reference(
        &mut self,
        reference: &NamedReference,
        parent_generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        match &reference.inner {
            NamedReferenceType::Inline { dt, .. } => {
                let mut schema = self.render_datatype(dt, parent_generics, path, depth + 1)?;
                self.apply_string_format(reference, &mut schema);
                Ok(schema)
            }
            NamedReferenceType::Recursive(cycle) => Err(Error::InfiniteRecursiveInlineType {
                path: path.into(),
                cycle: cycle.clone(),
            }),
            NamedReferenceType::Reference { generics, .. } => {
                let ndt = self
                    .types
                    .get(reference)
                    .ok_or_else(|| Error::dangling(path, format!("{reference:?}")))?;
                let generics = self.resolve_generics(ndt, generics, parent_generics);
                let key = self.definition_key(ndt, &generics);
                self.ensure_definition(ndt, key.clone(), generics, path)?;
                Ok(object([("$ref", string(self.ref_path(&key)))]))
            }
        }
    }

    /// JSON Schema string formats for well-known named types, keyed by the
    /// same name and module-path identity that `specta_typescript::semantic`
    /// matches on. Applied only when the type rendered as a plain string, so
    /// type overrides and remaps always win. Types whose wire form does not
    /// satisfy a format (`chrono::NaiveDateTime` has no offset) are absent.
    fn apply_string_format(&self, reference: &NamedReference, schema: &mut Value) {
        if !self.string_formats {
            return;
        }
        let Some(ndt) = self.types.get(reference) else {
            return;
        };
        let format = match (ndt.module_path.as_ref(), ndt.name.as_ref()) {
            ("chrono", "DateTime") | ("jiff", "Timestamp") => "date-time",
            ("chrono", "NaiveDate") | ("jiff::civil", "Date") => "date",
            ("url", "Url") => "uri",
            ("uuid", "Uuid") => "uuid",
            _ => return,
        };
        if let Value::Object(object) = schema
            && object.get("type").and_then(Value::as_str) == Some("string")
            && !object.contains_key("format")
        {
            object.insert("format".to_string(), string(format));
        }
    }

    fn resolve_generics(
        &self,
        ndt: &NamedDataType,
        reference_generics: &[(Generic, DataType)],
        parent_generics: &Generics,
    ) -> Generics {
        let mut generics = Generics::new();
        for (generic, ty) in reference_generics {
            generics.insert(
                generic.name().clone(),
                substitute_generics(ty, parent_generics),
            );
        }
        for generic in ndt.generics.iter() {
            if !generics.contains_key(&generic.name)
                && let Some(default) = &generic.default
            {
                generics.insert(
                    generic.name.clone(),
                    substitute_generics(default, &generics),
                );
            }
        }

        let resolved = generics.clone();
        for ty in generics.values_mut() {
            *ty = substitute_generics(ty, &resolved);
        }

        generics
    }

    fn render_list(
        &mut self,
        list: &List,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        let mut schema = Map::new();
        schema.insert("type".to_string(), string("array"));
        schema.insert(
            "items".to_string(),
            self.render_datatype(&list.ty, generics, path, depth + 1)?,
        );
        if let Some(length) = list.length {
            schema.insert("minItems".to_string(), number(length));
            schema.insert("maxItems".to_string(), number(length));
        }
        if list.unique {
            schema.insert("uniqueItems".to_string(), Value::Bool(true));
        }
        Ok(Value::Object(schema))
    }

    fn render_map(
        &mut self,
        map: &SpectaMap,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        if !self.is_valid_map_key(map.key_ty(), generics, 0) {
            return Err(Error::InvalidMapKey {
                path: path.into(),
                reason: "JSON object keys must be scalar string-like values".into(),
            });
        }

        let mut schema = Map::new();
        schema.insert("type".to_string(), string("object"));
        schema.insert(
            "additionalProperties".to_string(),
            self.render_datatype(map.value_ty(), generics, path, depth + 1)?,
        );
        if let Some(property_names) =
            self.map_key_schema(map.key_ty(), generics, path, depth + 1)?
        {
            schema.insert("propertyNames".to_string(), property_names);
        }

        Ok(Value::Object(schema))
    }

    fn is_valid_map_key(&self, dt: &DataType, generics: &Generics, depth: usize) -> bool {
        if depth > INLINE_RECURSION_LIMIT {
            return false;
        }

        match dt {
            DataType::Primitive(Primitive::f16 | Primitive::f128) => false,
            DataType::Primitive(_) => true,
            DataType::Generic(generic) => generics
                .get(generic.name())
                .is_none_or(|ty| self.is_valid_map_key(ty, generics, depth + 1)),
            DataType::Nullable(_) => false,
            DataType::Struct(strct) => match &strct.fields {
                Fields::Unnamed(fields) if fields.fields.len() == 1 => fields.fields[0]
                    .ty
                    .as_ref()
                    .is_some_and(|ty| self.is_valid_map_key(ty, generics, depth + 1)),
                _ => false,
            },
            DataType::Enum(enm) => {
                let untagged = enm.attributes.contains_key("serde:container:untagged");
                let rewritten = enm
                    .attributes
                    .contains_key("specta_serde:enum_repr_rewritten");
                enm.variants
                    .iter()
                    .filter(|(_, variant)| !variant.skip)
                    .all(|(_, variant)| match &variant.fields {
                        Fields::Unit => {
                            !untagged && !variant.attributes.contains_key("serde:variant:untagged")
                        }
                        Fields::Unnamed(fields) => {
                            let mut fields =
                                fields.fields.iter().filter_map(|field| field.ty.as_ref());
                            (untagged
                                || rewritten
                                || variant.attributes.contains_key("serde:variant:untagged"))
                                && fields.next().is_some_and(|ty| {
                                    fields.next().is_none()
                                        && self.is_valid_map_key(ty, generics, depth + 1)
                                })
                        }
                        Fields::Named(_) => false,
                    })
            }
            DataType::Reference(Reference::Named(reference)) => match &reference.inner {
                NamedReferenceType::Inline { dt, .. } => {
                    self.is_valid_map_key(dt, generics, depth + 1)
                }
                NamedReferenceType::Reference {
                    generics: reference_generics,
                    ..
                } => self.types.get(reference).is_some_and(|ndt| {
                    let resolved = self.resolve_generics(ndt, reference_generics, generics);
                    ndt.ty
                        .as_ref()
                        .is_some_and(|ty| self.is_valid_map_key(ty, &resolved, depth + 1))
                }),
                NamedReferenceType::Recursive(_) => false,
            },
            DataType::List(_)
            | DataType::Map(_)
            | DataType::Tuple(_)
            | DataType::Intersection(_)
            | DataType::Reference(Reference::Opaque(_)) => false,
        }
    }

    fn map_key_schema(
        &mut self,
        dt: &DataType,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Option<Value>, Error> {
        Ok(match dt {
            DataType::Primitive(Primitive::char) => Some(self.primitive_schema(&Primitive::char)),
            DataType::Primitive(Primitive::str) => None,
            DataType::Primitive(Primitive::bool) => Some(object([(
                "enum",
                Value::Array(vec![string("false"), string("true")]),
            )])),
            DataType::Primitive(Primitive::i8) => Some(pattern_schema(
                &signed_integer_key_pattern(i8::MIN.unsigned_abs().into(), i8::MAX as u128),
            )),
            DataType::Primitive(Primitive::i16) => Some(pattern_schema(
                &signed_integer_key_pattern(i16::MIN.unsigned_abs().into(), i16::MAX as u128),
            )),
            DataType::Primitive(Primitive::i32) => Some(pattern_schema(
                &signed_integer_key_pattern(i32::MIN.unsigned_abs().into(), i32::MAX as u128),
            )),
            DataType::Primitive(Primitive::i64) => Some(pattern_schema(
                &signed_integer_key_pattern(i64::MIN.unsigned_abs().into(), i64::MAX as u128),
            )),
            DataType::Primitive(Primitive::i128) => Some(pattern_schema(
                &signed_integer_key_pattern(i128::MIN.unsigned_abs(), i128::MAX as u128),
            )),
            DataType::Primitive(Primitive::isize) => Some(pattern_schema(
                &signed_integer_key_pattern(isize::MIN.unsigned_abs() as u128, isize::MAX as u128),
            )),
            DataType::Primitive(Primitive::u8) => Some(pattern_schema(
                &unsigned_integer_key_pattern(u8::MAX.into()),
            )),
            DataType::Primitive(Primitive::u16) => Some(pattern_schema(
                &unsigned_integer_key_pattern(u16::MAX.into()),
            )),
            DataType::Primitive(Primitive::u32) => Some(pattern_schema(
                &unsigned_integer_key_pattern(u32::MAX.into()),
            )),
            DataType::Primitive(Primitive::u64) => Some(pattern_schema(
                &unsigned_integer_key_pattern(u64::MAX.into()),
            )),
            DataType::Primitive(Primitive::u128) => {
                Some(pattern_schema(&unsigned_integer_key_pattern(u128::MAX)))
            }
            DataType::Primitive(Primitive::usize) => Some(pattern_schema(
                &unsigned_integer_key_pattern(usize::MAX as u128),
            )),
            DataType::Primitive(Primitive::f32 | Primitive::f64) => Some(pattern_schema(
                "^-?(0|[1-9][0-9]*)(\\.[0-9]+)?([eE][+-]?[0-9]+)?$",
            )),
            DataType::Primitive(Primitive::f16 | Primitive::f128) => None,
            DataType::Generic(generic) => generics
                .get(generic.name())
                .filter(|ty| *ty != dt)
                .map(|ty| self.map_key_schema(ty, generics, path, depth + 1))
                .transpose()?
                .flatten(),
            DataType::Struct(strct) => match &strct.fields {
                Fields::Unnamed(fields) => fields
                    .fields
                    .iter()
                    .filter_map(|field| field.ty.as_ref())
                    .next()
                    .map(|ty| self.map_key_schema(ty, generics, path, depth + 1))
                    .transpose()?
                    .flatten(),
                Fields::Unit | Fields::Named(_) => None,
            },
            DataType::Enum(enm) => {
                let untagged = enm.attributes.contains_key("serde:container:untagged");
                let rewritten = enm
                    .attributes
                    .contains_key("specta_serde:enum_repr_rewritten");
                let mut schemas = Vec::new();
                for (name, variant) in enm.variants.iter().filter(|(_, variant)| !variant.skip) {
                    let mut schema = match &variant.fields {
                        Fields::Unit
                            if !untagged
                                && !variant.attributes.contains_key("serde:variant:untagged") =>
                        {
                            object([("const", string(name))])
                        }
                        Fields::Unnamed(fields)
                            if untagged
                                || rewritten
                                || variant.attributes.contains_key("serde:variant:untagged") =>
                        {
                            let Some(field) = fields.fields.iter().find(|field| field.ty.is_some())
                            else {
                                continue;
                            };
                            let Some(ty) = field.ty.as_ref() else {
                                continue;
                            };
                            let Some(mut schema) =
                                self.map_key_schema(ty, generics, path, depth + 1)?
                            else {
                                return Ok(None);
                            };
                            self.apply_metadata(
                                &mut schema,
                                None,
                                &field.docs,
                                field.deprecated.as_deref(),
                            );
                            schema
                        }
                        _ => continue,
                    };
                    self.apply_metadata(
                        &mut schema,
                        None,
                        &variant.docs,
                        variant.deprecated.as_deref(),
                    );
                    schemas.push(schema);
                }
                match schemas.as_slice() {
                    [] => Some(Value::Bool(false)),
                    [schema] => Some(schema.clone()),
                    _ => Some(object([("anyOf", Value::Array(schemas))])),
                }
            }
            DataType::Reference(Reference::Named(reference)) => match &reference.inner {
                NamedReferenceType::Inline { dt, .. } => {
                    self.map_key_schema(dt, generics, path, depth + 1)?
                }
                NamedReferenceType::Reference {
                    generics: reference_generics,
                    ..
                } => {
                    let ndt = self
                        .types
                        .get(reference)
                        .ok_or_else(|| Error::dangling(path, format!("{reference:?}")))?;
                    let resolved = self.resolve_generics(ndt, reference_generics, generics);
                    if matches!(
                        &ndt.ty,
                        Some(DataType::Enum(enm)) if enum_is_string_unit_only(enm)
                    ) {
                        Some(self.render_named_reference(reference, generics, path, depth + 1)?)
                    } else {
                        ndt.ty
                            .as_ref()
                            .map(|ty| self.map_key_schema(ty, &resolved, path, depth + 1))
                            .transpose()?
                            .flatten()
                    }
                }
                NamedReferenceType::Recursive(_) => None,
            },
            DataType::Nullable(_) => None,
            _ => None,
        })
    }

    /// Whether a named object must reject undeclared properties.
    ///
    /// The default policy (exact serialization shapes) closes every object.
    /// Deserialization-compatible mode (`allow_additional_properties`) leaves
    /// objects open to match Serde's default of ignoring unknown fields, but an
    /// authored `#[serde(deny_unknown_fields)]` still closes the object because
    /// Serde itself rejects the extra keys.
    fn deny_unknown_fields(&self, container_denies: bool) -> bool {
        container_denies || !self.allow_additional_properties
    }

    fn render_struct(
        &mut self,
        strct: &Struct,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        let deny = self.deny_unknown_fields(
            strct
                .attributes
                .contains_key("serde:container:deny_unknown_fields"),
        );
        self.render_fields(&strct.fields, generics, path, depth, deny)
    }

    fn render_fields(
        &mut self,
        fields: &Fields,
        generics: &Generics,
        path: &str,
        depth: usize,
        deny_unknown_fields: bool,
    ) -> Result<Value, Error> {
        match fields {
            Fields::Unit => Ok(object([("type", string("null"))])),
            Fields::Unnamed(fields) => {
                self.render_unnamed_fields(&fields.fields, generics, path, depth)
            }
            Fields::Named(fields) => {
                let mut properties = Map::new();
                let mut required = Vec::new();

                for (name, field) in &fields.fields {
                    let Some(ty) = &field.ty else {
                        continue;
                    };

                    let field_path = format!("{path}.{name}");
                    let mut schema = self.render_datatype(ty, generics, &field_path, depth + 1)?;
                    self.apply_metadata(
                        &mut schema,
                        None,
                        &field.docs,
                        field.deprecated.as_deref(),
                    );
                    // A repeated field name overwrites its property, so its
                    // `required` entry must not repeat either: `required`
                    // demands unique items in every JSON Schema dialect.
                    if properties.insert(name.to_string(), schema).is_some() {
                        required
                            .retain(|existing: &Value| existing.as_str() != Some(name.as_ref()));
                    }
                    if !field.optional {
                        required.push(string(name.as_ref()));
                    }
                }

                let mut schema = Map::new();
                schema.insert("type".to_string(), string("object"));
                schema.insert("properties".to_string(), Value::Object(properties));
                if !required.is_empty() {
                    schema.insert("required".to_string(), Value::Array(required));
                }
                if deny_unknown_fields {
                    schema.insert("additionalProperties".to_string(), Value::Bool(false));
                }
                Ok(Value::Object(schema))
            }
        }
    }

    fn render_unnamed_fields(
        &mut self,
        fields: &[Field],
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        // Skipped `ty: None` slots (kept by skip-reduced tuples to preserve
        // their declared arity) are off-wire — serde emits only the live
        // elements — so both the prefix items and the size bounds are
        // computed over live fields only.
        let live = fields
            .iter()
            .filter_map(|field| field.ty.as_ref().map(|ty| (field, ty)))
            .collect::<Vec<_>>();
        let items = live
            .iter()
            .enumerate()
            .map(|(idx, (field, ty))| -> Result<_, Error> {
                let mut schema =
                    self.render_datatype(ty, generics, &format!("{path}.{idx}"), depth + 1)?;
                self.apply_metadata(&mut schema, None, &field.docs, field.deprecated.as_deref());
                Ok(schema)
            })
            .collect::<Result<Vec<_>, _>>()?;
        if fields.len() == 1
            && let Some(item) = items.first()
        {
            return Ok(item.clone());
        }
        // serde accepts sequences truncated anywhere inside the trailing run
        // of defaulted (`optional`) elements, so those don't count toward
        // `minItems`. A single declared field is a newtype (bare wire value,
        // nothing to omit), so its `optional` flag is ignored — mirroring
        // the TypeScript renderer.
        let mut min_items = items.len();
        if fields.len() > 1 {
            min_items = 0;
            for (idx, (field, _)) in live.iter().enumerate() {
                if !field.optional {
                    min_items = idx + 1;
                }
            }
        }
        Ok(self.tuple_schema(items, min_items))
    }

    fn render_tuple(
        &mut self,
        tuple: &Tuple,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        if tuple.elements.is_empty() {
            return Ok(object([("type", string("null"))]));
        }

        let items = tuple
            .elements
            .iter()
            .enumerate()
            .map(|(idx, ty)| {
                self.render_datatype(ty, generics, &format!("{path}.{idx}"), depth + 1)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let min_items = items.len();
        Ok(self.tuple_schema(items, min_items))
    }

    fn tuple_schema(&self, items: Vec<Value>, min_items: usize) -> Value {
        let mut schema = Map::new();
        schema.insert("type".to_string(), string("array"));
        if items.is_empty() {
            schema.insert("items".to_string(), Value::Bool(false));
        } else if self.schema_version.uses_prefix_items() {
            schema.insert("prefixItems".to_string(), Value::Array(items.clone()));
            schema.insert("items".to_string(), Value::Bool(false));
        } else {
            schema.insert("items".to_string(), Value::Array(items.clone()));
            schema.insert("additionalItems".to_string(), Value::Bool(false));
        }
        schema.insert("minItems".to_string(), number(min_items));
        schema.insert("maxItems".to_string(), number(items.len()));
        Value::Object(schema)
    }

    fn render_enum(
        &mut self,
        enm: &Enum,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        let untagged = enm.attributes.contains_key("serde:container:untagged");
        let rewritten = enm
            .attributes
            .contains_key("specta_serde:enum_repr_rewritten");
        // Serde applies a container's `deny_unknown_fields` to each variant's
        // named-field payload, so it is threaded through to `render_variant`.
        let deny_unknown_fields = self.deny_unknown_fields(
            enm.attributes
                .contains_key("serde:container:deny_unknown_fields"),
        );
        let mut variants = enm
            .variants
            .iter()
            .filter(|(_, variant)| !variant.skip)
            .map(|(name, variant)| {
                self.render_variant(
                    name.as_ref(),
                    variant,
                    untagged,
                    rewritten,
                    deny_unknown_fields,
                    generics,
                    path,
                    depth + 1,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;

        if rewritten {
            let other_variants = enm
                .variants
                .iter()
                .filter(|(_, variant)| !variant.skip)
                .map(|(_, variant)| {
                    variant
                        .attributes
                        .contains_key("specta_serde:variant_other")
                })
                .collect::<Vec<_>>();
            exclude_known_discriminants(&mut variants, &other_variants);
        }

        let rewritten_may_overlap = rewritten
            && enm
                .variants
                .iter()
                .filter(|(_, variant)| !variant.skip)
                .zip(&variants)
                .any(|((name, _), schema)| {
                    !schema_has_const(schema, name) && !schema_has_property(schema, name)
                });
        let any_of = self.allow_additional_properties
            || untagged
            || rewritten_may_overlap
            || enm.variants.iter().any(|(_, variant)| {
                !variant.skip && variant.attributes.contains_key("serde:variant:untagged")
            });

        match variants.as_slice() {
            [] => Ok(Value::Bool(false)),
            [variant] => Ok(variant.clone()),
            _ if any_of => Ok(object([("anyOf", Value::Array(variants))])),
            _ => Ok(object([("oneOf", Value::Array(variants))])),
        }
    }

    fn render_variant(
        &mut self,
        name: &str,
        variant: &Variant,
        untagged: bool,
        rewritten: bool,
        deny_unknown_fields: bool,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        let schema = if untagged || variant.attributes.contains_key("serde:variant:untagged") {
            self.render_untagged_variant(variant, deny_unknown_fields, generics, path, depth)?
        } else {
            match &variant.fields {
                Fields::Unit => object([("const", string(name))]),
                Fields::Unnamed(fields) => {
                    let rewritten_payload = if rewritten
                        && let [field] = fields.fields.as_slice()
                        && let Some(ty) = &field.ty
                    {
                        let payload = self.render_datatype(ty, generics, path, depth + 1)?;
                        (!schema_is_const(&payload, name)).then_some(payload)
                    } else {
                        None
                    };

                    if let Some(payload) = rewritten_payload {
                        payload
                    } else {
                        let payload =
                            self.render_unnamed_fields(&fields.fields, generics, path, depth + 1)?;
                        if rewritten && schema_is_const(&payload, name) {
                            object([("const", string(name))])
                        } else {
                            self.external_variant_schema(name, payload)
                        }
                    }
                }
                Fields::Named(fields) => {
                    // A specta-serde rewritten external variant renders its
                    // one-key tag wrapper here (not through
                    // `external_variant_schema`), and Serde rejects a second key
                    // in that wrapper even without `deny_unknown_fields`, so it
                    // stays closed regardless of the schema policy.
                    let strict_wrapper =
                        rewritten && variant.attributes.contains_key("specta:strict_object");
                    let payload = self.render_fields(
                        &Fields::Named(fields.clone()),
                        generics,
                        path,
                        depth + 1,
                        deny_unknown_fields || strict_wrapper,
                    )?;
                    if rewritten {
                        payload
                    } else {
                        self.external_variant_schema(name, payload)
                    }
                }
            }
        };

        let mut schema = schema;
        self.apply_metadata(
            &mut schema,
            None,
            &variant.docs,
            variant.deprecated.as_deref(),
        );
        Ok(schema)
    }

    fn render_untagged_variant(
        &mut self,
        variant: &Variant,
        deny_unknown_fields: bool,
        generics: &Generics,
        path: &str,
        depth: usize,
    ) -> Result<Value, Error> {
        match &variant.fields {
            Fields::Unit => Ok(object([("type", string("null"))])),
            Fields::Unnamed(fields) => {
                if let [field] = fields.fields.as_slice() {
                    return field.ty.as_ref().map_or_else(
                        || Ok(Value::Object(Map::new())),
                        |ty| self.render_datatype(ty, generics, path, depth + 1),
                    );
                }

                self.render_unnamed_fields(&fields.fields, generics, path, depth + 1)
            }
            Fields::Named(fields) => self.render_fields(
                &Fields::Named(fields.clone()),
                generics,
                path,
                depth + 1,
                deny_unknown_fields,
            ),
        }
    }

    /// Wrapper for an externally-tagged variant that has *not* been rewritten by
    /// specta-serde (no Serde format applied). Serde's external tagging accepts
    /// exactly one key, so this is strict regardless of the schema policy.
    ///
    /// A rewritten external variant never reaches here: it renders as a named
    /// object through `render_fields`, where the same one-key rule is applied
    /// via `specta:strict_object`.
    fn external_variant_schema(&self, name: &str, payload: Value) -> Value {
        let mut properties = Map::new();
        properties.insert(name.to_string(), payload);
        object([
            ("type", string("object")),
            ("required", Value::Array(vec![string(name)])),
            ("properties", Value::Object(properties)),
            ("additionalProperties", Value::Bool(false)),
        ])
    }

    fn apply_metadata(
        &self,
        schema: &mut Value,
        title: Option<&str>,
        docs: &str,
        deprecated: Option<&Deprecated>,
    ) {
        if !schema.is_object() {
            if title.is_none() && docs.is_empty() && deprecated.is_none() {
                return;
            }
            let inner = std::mem::replace(schema, Value::Object(Map::new()));
            *schema = object([("allOf", Value::Array(vec![inner]))]);
        }
        let Value::Object(schema) = schema else {
            unreachable!("boolean schemas with metadata are wrapped above")
        };

        if matches!(self.schema_version, SchemaVersion::Draft7)
            && schema.contains_key("$ref")
            && (title.is_some() || !docs.is_empty() || deprecated.is_some())
        {
            let reference = std::mem::take(schema);
            schema.insert(
                "allOf".to_string(),
                Value::Array(vec![Value::Object(reference)]),
            );
        }

        if let Some(title) = title {
            schema.insert("title".to_string(), string(title));
        }
        let description = metadata_description(docs, deprecated);
        if !description.is_empty() {
            let description = schema
                .get("description")
                .and_then(Value::as_str)
                .filter(|existing| *existing != description)
                .map_or(description.clone(), |existing| {
                    format!("{description}\n\n{existing}")
                });
            schema.insert("description".to_string(), string(description));
        }
        if deprecated.is_some() {
            schema.insert("deprecated".to_string(), Value::Bool(true));
        }
    }

    fn ref_path(&self, key: &str) -> String {
        format!(
            "#/{}/{}",
            self.schema_version.definitions_key(),
            encode_ref_token(key)
        )
    }

    fn definition_key(&self, ndt: &NamedDataType, generics: &Generics) -> String {
        let mut key = if self.name_counts.get(&ndt.name).copied().unwrap_or_default() > 1
            && !ndt.module_path.is_empty()
        {
            format!("{}::{}", ndt.module_path, ndt.name)
        } else {
            ndt.name.to_string()
        };

        if !generics.is_empty() {
            key.push('<');
            key.push_str(
                &ndt.generics
                    .iter()
                    .filter_map(|generic| generics.get(&generic.name))
                    .map(|ty| self.datatype_key(ty))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            key.push('>');
        }

        key
    }

    fn datatype_key(&self, dt: &DataType) -> String {
        match dt {
            DataType::Primitive(primitive) => format!("{primitive:?}"),
            DataType::Generic(generic) => generic.name().to_string(),
            DataType::List(list) => format!("Array_{}", self.datatype_key(&list.ty)),
            DataType::Map(map) => format!(
                "Map_{}_{}",
                self.datatype_key(map.key_ty()),
                self.datatype_key(map.value_ty())
            ),
            DataType::Nullable(inner) => format!("Nullable_{}", self.datatype_key(inner)),
            DataType::Tuple(tuple) => format!(
                "Tuple_{}",
                tuple
                    .elements
                    .iter()
                    .map(|ty| self.datatype_key(ty))
                    .collect::<Vec<_>>()
                    .join("_")
            ),
            DataType::Reference(Reference::Named(reference)) => self
                .types
                .get(reference)
                .map(|ndt| match &reference.inner {
                    NamedReferenceType::Reference { generics, .. } => {
                        let generics = self.resolve_generics(ndt, generics, &Generics::new());
                        self.definition_key(ndt, &generics)
                    }
                    _ => self.definition_key(ndt, &Generics::new()),
                })
                .unwrap_or_else(|| "Reference".to_string()),
            DataType::Reference(Reference::Opaque(reference)) => reference.type_name().to_string(),
            other => format!("{other:?}"),
        }
    }
}

fn generic_complexity(generics: &Generics) -> usize {
    generics.values().map(datatype_complexity).sum()
}

fn datatype_complexity(dt: &DataType) -> usize {
    1 + match dt {
        DataType::Primitive(_)
        | DataType::Generic(_)
        | DataType::Reference(Reference::Opaque(_)) => 0,
        DataType::List(list) => datatype_complexity(&list.ty),
        DataType::Map(map) => {
            datatype_complexity(map.key_ty()) + datatype_complexity(map.value_ty())
        }
        DataType::Struct(strct) => fields_complexity(&strct.fields),
        DataType::Enum(enm) => enm
            .variants
            .iter()
            .map(|(_, variant)| fields_complexity(&variant.fields))
            .sum(),
        DataType::Tuple(tuple) => tuple.elements.iter().map(datatype_complexity).sum(),
        DataType::Nullable(inner) => datatype_complexity(inner),
        DataType::Intersection(types) => types.iter().map(datatype_complexity).sum(),
        DataType::Reference(Reference::Named(reference)) => match &reference.inner {
            NamedReferenceType::Inline { dt, .. } => datatype_complexity(dt),
            NamedReferenceType::Reference { generics, .. } => {
                generics.iter().map(|(_, ty)| datatype_complexity(ty)).sum()
            }
            NamedReferenceType::Recursive(_) => 0,
        },
    }
}

fn fields_complexity(fields: &Fields) -> usize {
    match fields {
        Fields::Unit => 0,
        Fields::Unnamed(fields) => fields
            .fields
            .iter()
            .filter_map(|field| field.ty.as_ref())
            .map(datatype_complexity)
            .sum(),
        Fields::Named(fields) => fields
            .fields
            .iter()
            .filter_map(|(_, field)| field.ty.as_ref())
            .map(datatype_complexity)
            .sum(),
    }
}

fn substitute_generics(dt: &DataType, generics: &Generics) -> DataType {
    let mut dt = dt.clone();
    substitute_generics_mut(&mut dt, generics, &mut BTreeSet::new());
    dt
}

fn substitute_generics_mut(
    dt: &mut DataType,
    generics: &Generics,
    active: &mut BTreeSet<Cow<'static, str>>,
) {
    if let DataType::Generic(generic) = dt {
        let name = generic.name().clone();
        let inserted = active.insert(name.clone());
        if inserted && let Some(replacement) = generics.get(&name) {
            *dt = replacement.clone();
            substitute_generics_mut(dt, generics, active);
        }
        if inserted {
            active.remove(&name);
        }
        return;
    }

    match dt {
        DataType::List(list) => substitute_generics_mut(&mut list.ty, generics, active),
        DataType::Map(map) => {
            substitute_generics_mut(map.key_ty_mut(), generics, active);
            substitute_generics_mut(map.value_ty_mut(), generics, active);
        }
        DataType::Struct(strct) => substitute_fields(&mut strct.fields, generics, active),
        DataType::Enum(enm) => {
            for (_, variant) in &mut enm.variants {
                substitute_fields(&mut variant.fields, generics, active);
            }
        }
        DataType::Tuple(tuple) => {
            for ty in &mut tuple.elements {
                substitute_generics_mut(ty, generics, active);
            }
        }
        DataType::Nullable(inner) => substitute_generics_mut(inner, generics, active),
        DataType::Intersection(types) => {
            for ty in types {
                substitute_generics_mut(ty, generics, active);
            }
        }
        DataType::Reference(Reference::Named(reference)) => match &mut reference.inner {
            NamedReferenceType::Inline { dt, .. } => substitute_generics_mut(dt, generics, active),
            NamedReferenceType::Reference {
                generics: reference_generics,
                ..
            } => {
                for (_, ty) in reference_generics {
                    substitute_generics_mut(ty, generics, active);
                }
            }
            NamedReferenceType::Recursive(_) => {}
        },
        DataType::Primitive(_)
        | DataType::Generic(_)
        | DataType::Reference(Reference::Opaque(_)) => {}
    }
}

/// Declarations whose names take part in duplicate-name qualification.
///
/// A body-less declaration only becomes a definition when a plain reference
/// points at it; one that is written inline never does. Its name still counts
/// when it appears in a definition key (`Wrapper<Foo>`) or in a generic
/// default, because rendering substitutes both into a `$ref`.
fn definition_targets(types: &Types) -> HashSet<NamedReference> {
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
                    generics.iter().for_each(|(_, dt)| {
                        walk(dt, out);
                        // A generic argument names the instantiation's key.
                        walk_key(dt, out);
                    });
                }
                _ => {}
            },
            DataType::Reference(Reference::Opaque(_))
            | DataType::Primitive(_)
            | DataType::Generic(_) => {}
        }
    }

    /// Records the declarations whose names appear in a definition key.
    ///
    /// `Renderer::datatype_key` resolves every named type in a key position to
    /// its declaration's name, including one that is only inlined or recursed
    /// at the use site. Those names therefore have to be counted too.
    fn walk_key(dt: &DataType, out: &mut HashSet<NamedReference>) {
        match dt {
            DataType::List(list) => walk_key(&list.ty, out),
            DataType::Map(map) => {
                walk_key(map.key_ty(), out);
                walk_key(map.value_ty(), out);
            }
            DataType::Tuple(tuple) => tuple.elements.iter().for_each(|dt| walk_key(dt, out)),
            DataType::Nullable(inner) => walk_key(inner, out),
            DataType::Reference(Reference::Named(reference)) => {
                out.insert(reference.with_generics(Vec::new()));
                if let NamedReferenceType::Reference { generics, .. } = &reference.inner {
                    generics.iter().for_each(|(_, dt)| walk_key(dt, out));
                }
            }
            // The remaining variants render with `Debug` in `datatype_key`, so
            // they resolve no declarations.
            DataType::Primitive(_)
            | DataType::Generic(_)
            | DataType::Struct(_)
            | DataType::Enum(_)
            | DataType::Intersection(_)
            | DataType::Reference(Reference::Opaque(_)) => {}
        }
    }

    let mut out = HashSet::new();
    for root in types.roots() {
        walk(root, &mut out);
    }
    for ndt in types.iter_unsorted() {
        if let Some(ty) = &ndt.ty {
            walk(ty, &mut out);
        }
        // A default is substituted into the declaration's key and into any
        // value the generic renders as.
        for generic in ndt.generics.iter() {
            if let Some(default) = &generic.default {
                walk(default, &mut out);
                walk_key(default, &mut out);
            }
        }
    }
    out
}

fn substitute_fields(
    fields: &mut Fields,
    generics: &Generics,
    active: &mut BTreeSet<Cow<'static, str>>,
) {
    let fields: Vec<_> = match fields {
        Fields::Unit => return,
        Fields::Unnamed(fields) => fields
            .fields
            .iter_mut()
            .map(|field| &mut field.ty)
            .collect(),
        Fields::Named(fields) => fields
            .fields
            .iter_mut()
            .map(|(_, field)| &mut field.ty)
            .collect(),
    };
    for ty in fields.into_iter().flatten() {
        substitute_generics_mut(ty, generics, active);
    }
}

fn default_generics(ndt: &NamedDataType) -> Generics {
    let mut generics = Generics::new();
    for generic in ndt.generics.iter() {
        if let Some(default) = &generic.default {
            generics.insert(
                generic.name.clone(),
                substitute_generics(default, &generics),
            );
        }
    }
    generics
}

impl Renderer<'_> {
    /// A primitive's schema, with an OpenAPI-style `format` annotation when
    /// [`number formats`](crate::JsonSchema::number_formats) are enabled.
    fn primitive_schema(&self, primitive: &Primitive) -> Value {
        let mut schema = primitive_schema(primitive);
        if self.number_formats
            && let Some(format) = number_format(primitive)
            && let Value::Object(object) = &mut schema
        {
            object.insert("format".to_string(), string(format));
        }
        schema
    }
}

/// The OpenAPI `format` for a numeric primitive: `int32` when every value
/// fits a signed 32-bit integer, `int64` for wider integers (`u64` included,
/// by the OpenAPI convention; the bounds state the exact range), and
/// `float`/`double` for the IEEE 754 sizes. Widths OpenAPI has no name for
/// get none.
fn number_format(primitive: &Primitive) -> Option<&'static str> {
    match primitive {
        Primitive::i8 | Primitive::i16 | Primitive::i32 | Primitive::u8 | Primitive::u16 => {
            Some("int32")
        }
        Primitive::i64 | Primitive::isize | Primitive::u32 | Primitive::u64 | Primitive::usize => {
            Some("int64")
        }
        Primitive::f32 => Some("float"),
        Primitive::f64 => Some("double"),
        _ => None,
    }
}

fn primitive_schema(primitive: &Primitive) -> Value {
    match primitive {
        Primitive::bool => object([("type", string("boolean"))]),
        Primitive::str => object([("type", string("string"))]),
        Primitive::char => object([
            ("type", string("string")),
            ("minLength", number(1)),
            ("maxLength", number(1)),
        ]),
        Primitive::i8 => integer(Some(i8::MIN.into()), Some(i8::MAX.into())),
        Primitive::i16 => integer(Some(i16::MIN.into()), Some(i16::MAX.into())),
        Primitive::i32 => integer(Some(i32::MIN.into()), Some(i32::MAX.into())),
        Primitive::i64 => integer(Some(i64::MIN.into()), Some(i64::MAX.into())),
        Primitive::i128 => integer(None, None),
        Primitive::isize => integer(Some(isize::MIN.into()), Some(isize::MAX.into())),
        Primitive::u8 => integer(Some(0.into()), Some(u8::MAX.into())),
        Primitive::u16 => integer(Some(0.into()), Some(u16::MAX.into())),
        Primitive::u32 => integer(Some(0.into()), Some(u32::MAX.into())),
        Primitive::u64 => integer(Some(0.into()), Some(u64::MAX.into())),
        Primitive::u128 => integer(Some(0.into()), None),
        Primitive::usize => integer(Some(0.into()), Some(usize::MAX.into())),
        Primitive::f16 | Primitive::f32 | Primitive::f64 | Primitive::f128 => number_schema(None),
    }
}

fn integer(minimum: Option<Number>, maximum: Option<Number>) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_string(), string("integer"));
    if let Some(minimum) = minimum {
        schema.insert("minimum".to_string(), Value::Number(minimum));
    }
    if let Some(maximum) = maximum {
        schema.insert("maximum".to_string(), Value::Number(maximum));
    }
    Value::Object(schema)
}

fn number_schema(format: Option<&str>) -> Value {
    let mut schema = Map::new();
    schema.insert("type".to_string(), string("number"));
    if let Some(format) = format {
        schema.insert("format".to_string(), string(format));
    }
    Value::Object(schema)
}

fn pattern_schema(pattern: &str) -> Value {
    object([("type", string("string")), ("pattern", string(pattern))])
}

fn unsigned_integer_key_pattern(maximum: u128) -> String {
    format!("^({})$", bounded_decimal_pattern(maximum))
}

fn signed_integer_key_pattern(negative_maximum: u128, positive_maximum: u128) -> String {
    format!(
        "^({}|-({}))$",
        bounded_decimal_pattern(positive_maximum),
        bounded_decimal_pattern(negative_maximum)
    )
}

fn bounded_decimal_pattern(maximum: u128) -> String {
    let maximum = maximum.to_string();
    let digits = maximum.as_bytes();
    let mut alternatives = vec!["0".to_string()];

    if digits.len() == 2 {
        alternatives.push("[1-9]".to_string());
    } else if digits.len() > 2 {
        alternatives.push(format!("[1-9][0-9]{{0,{}}}", digits.len() - 2));
    }

    for (index, digit) in digits.iter().enumerate() {
        let lower = if index == 0 { b'1' } else { b'0' };
        if *digit <= lower {
            continue;
        }

        let mut alternative = maximum[..index].to_string();
        let upper = digit - 1;
        if lower == upper {
            alternative.push(char::from(lower));
        } else {
            alternative.push_str(&format!("[{}-{}]", char::from(lower), char::from(upper)));
        }

        let remaining = digits.len() - index - 1;
        match remaining {
            0 => {}
            1 => alternative.push_str("[0-9]"),
            _ => alternative.push_str(&format!("[0-9]{{{remaining}}}")),
        }
        alternatives.push(alternative);
    }

    alternatives.push(maximum);
    alternatives.join("|")
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn string(value: impl AsRef<str>) -> Value {
    Value::String(value.as_ref().to_string())
}

fn number(value: usize) -> Value {
    Value::Number(Number::from(value))
}

fn rust_type_path(ndt: &NamedDataType) -> String {
    if ndt.module_path.is_empty() {
        ndt.name.to_string()
    } else {
        format!("{}::{}", ndt.module_path, ndt.name)
    }
}

fn enum_is_string_unit_only(enm: &Enum) -> bool {
    let rewritten = enm
        .attributes
        .contains_key("specta_serde:enum_repr_rewritten");
    (rewritten || !enm.attributes.contains_key("serde:container:untagged"))
        && enm
            .variants
            .iter()
            .filter(|(_, variant)| !variant.skip)
            .all(|(_, variant)| {
                if rewritten {
                    let Fields::Unnamed(fields) = &variant.fields else {
                        return false;
                    };
                    let [field] = fields.fields.as_slice() else {
                        return false;
                    };
                    field.ty.as_ref().is_some_and(is_string_literal_datatype)
                } else {
                    matches!(variant.fields, Fields::Unit)
                        && !variant.attributes.contains_key("serde:variant:untagged")
                }
            })
}

fn is_string_literal_datatype(dt: &DataType) -> bool {
    let DataType::Enum(enm) = dt else {
        return false;
    };
    enm.attributes
        .contains_key("specta_serde:enum_repr_rewritten")
        && matches!(enm.variants.as_slice(), [(_, variant)] if matches!(variant.fields, Fields::Unit))
}

fn metadata_description(docs: &str, deprecated: Option<&Deprecated>) -> String {
    let mut description = docs.to_string();
    let Some(deprecated) = deprecated else {
        return description;
    };
    let Some(note) = deprecated.note.as_deref().filter(|note| !note.is_empty()) else {
        return description;
    };

    if !description.is_empty() && !description.ends_with('\n') {
        description.push('\n');
    }
    description.push_str("Deprecated");
    if let Some(since) = &deprecated.since {
        description.push_str(" since ");
        description.push_str(since);
    }
    description.push_str(": ");
    description.push_str(note);
    description
}

fn merge_object_intersection(parts: &[Value], deny_unknown_fields: bool) -> Option<Value> {
    let mut properties = Map::new();
    let mut required = Vec::new();

    for part in parts {
        let part = part.as_object()?;
        if part.get("type").and_then(Value::as_str) != Some("object") {
            return None;
        }

        for (name, property) in part.get("properties")?.as_object()? {
            if let Some(existing) = properties.remove(name) {
                properties.insert(
                    name.clone(),
                    object([("allOf", Value::Array(vec![existing, property.clone()]))]),
                );
            } else {
                properties.insert(name.clone(), property.clone());
            }
        }

        if let Some(part_required) = part.get("required").and_then(Value::as_array) {
            for name in part_required {
                if !required.contains(name) {
                    required.push(name.clone());
                }
            }
        }
    }

    let mut schema = Map::new();
    schema.insert("type".to_string(), string("object"));
    schema.insert("properties".to_string(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".to_string(), Value::Array(required));
    }
    if deny_unknown_fields {
        schema.insert("additionalProperties".to_string(), Value::Bool(false));
    }
    Some(Value::Object(schema))
}

fn collect_finite_object_properties(
    schema: &Value,
    properties: &mut BTreeSet<String>,
    saw_object: &mut bool,
) -> bool {
    if let Some(schemas) = schema.as_array() {
        return schemas
            .iter()
            .all(|schema| collect_finite_object_properties(schema, properties, saw_object));
    }
    let Some(schema) = schema.as_object() else {
        return true;
    };

    if schema.contains_key("$ref") {
        return false;
    }
    if schema.get("type").and_then(Value::as_str) == Some("object") {
        *saw_object = true;
        if schema
            .get("additionalProperties")
            .is_some_and(|additional| additional != &Value::Bool(false))
        {
            return false;
        }
        if let Some(schema_properties) = schema.get("properties").and_then(Value::as_object) {
            properties.extend(schema_properties.keys().cloned());
        }
    }

    ["allOf", "anyOf", "oneOf"]
        .into_iter()
        .filter_map(|keyword| schema.get(keyword).and_then(Value::as_array))
        .flatten()
        .all(|schema| collect_finite_object_properties(schema, properties, saw_object))
}

pub(crate) fn encode_ref_token(value: &str) -> String {
    let pointer = value.replace('~', "~0").replace('/', "~1");
    let mut encoded = String::with_capacity(pointer.len());
    for byte in pointer.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn schema_has_const(schema: &Value, value: &str) -> bool {
    match schema {
        Value::Object(schema) => {
            schema
                .get("const")
                .and_then(Value::as_str)
                .is_some_and(|const_| const_ == value)
                || schema
                    .values()
                    .any(|value_| schema_has_const(value_, value))
        }
        Value::Array(values) => values.iter().any(|value_| schema_has_const(value_, value)),
        _ => false,
    }
}

fn exclude_known_discriminants(variants: &mut [Value], other_variants: &[bool]) {
    let mut properties = BTreeMap::<Option<String>, BTreeSet<String>>::new();
    for variant in variants.iter() {
        collect_fixed_discriminants(variant, &mut properties);
    }
    for (variant, is_other) in variants.iter_mut().zip(other_variants) {
        if *is_other {
            exclude_discriminants(variant, &properties);
        }
    }
}

fn collect_fixed_discriminants(
    schema: &Value,
    discriminants: &mut BTreeMap<Option<String>, BTreeSet<String>>,
) {
    let Some(schema) = schema.as_object() else {
        return;
    };
    if let Some(value) = schema.get("const").and_then(Value::as_str) {
        discriminants.entry(None).or_default().insert(value.into());
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            if let Some(value) = property.get("const").and_then(Value::as_str) {
                discriminants
                    .entry(Some(name.clone()))
                    .or_default()
                    .insert(value.into());
            }
        }
    }
    for schemas in ["allOf", "anyOf", "oneOf"]
        .into_iter()
        .filter_map(|keyword| schema.get(keyword).and_then(Value::as_array))
    {
        for schema in schemas {
            collect_fixed_discriminants(schema, discriminants);
        }
    }
}

fn exclude_discriminants(
    schema: &mut Value,
    discriminants: &BTreeMap<Option<String>, BTreeSet<String>>,
) {
    let Some(schema) = schema.as_object_mut() else {
        return;
    };
    if schema.get("type").and_then(Value::as_str) == Some("string")
        && let Some(values) = discriminants.get(&None)
    {
        schema.insert("not".into(), enum_schema(values));
    }
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for (name, property) in properties {
            let Some(values) = discriminants.get(&Some(name.clone())) else {
                continue;
            };
            let Some(property) = property.as_object_mut() else {
                continue;
            };
            if property.get("type").and_then(Value::as_str) == Some("string") {
                property.insert("not".into(), enum_schema(values));
            }
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(schemas) = schema.get_mut(keyword).and_then(Value::as_array_mut) {
            for schema in schemas {
                exclude_discriminants(schema, discriminants);
            }
        }
    }
}

fn enum_schema(values: &BTreeSet<String>) -> Value {
    object([("enum", Value::Array(values.iter().map(string).collect()))])
}

fn schema_is_const(schema: &Value, value: &str) -> bool {
    schema
        .as_object()
        .and_then(|schema| schema.get("const"))
        .and_then(Value::as_str)
        .is_some_and(|const_| const_ == value)
}

fn schema_has_property(schema: &Value, property: &str) -> bool {
    schema
        .as_object()
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .is_some_and(|properties| properties.contains_key(property))
}
