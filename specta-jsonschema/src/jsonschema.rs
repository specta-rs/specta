use std::{borrow::Cow, path::Path};

use serde_json::{Map, Value};
use specta::{Format, Type, Types};

use crate::{Error, SchemaVersion, render::Renderer};

/// JSON Schema exporter.
#[derive(Debug, Default, Clone)]
#[non_exhaustive]
pub struct JsonSchema {
    schema_version: SchemaVersion,
    id: Option<Cow<'static, str>>,
    title: Option<Cow<'static, str>>,
    description: Option<Cow<'static, str>>,
    comment: Option<Cow<'static, str>>,
    allow_additional_properties: bool,
    number_formats: bool,
    string_formats: bool,
}

impl JsonSchema {
    /// Construct a new exporter with default options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Configure the JSON Schema draft version.
    pub fn schema_version(mut self, version: SchemaVersion) -> Self {
        self.schema_version = version;
        self
    }

    /// Configure the root schema `$id` URI.
    pub fn id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Configure the root schema title.
    pub fn title(mut self, title: impl Into<Cow<'static, str>>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Configure the root schema description.
    pub fn description(mut self, description: impl Into<Cow<'static, str>>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Configure a root `$comment` value.
    pub fn comment(mut self, comment: impl Into<Cow<'static, str>>) -> Self {
        self.comment = Some(comment.into());
        self
    }

    /// Allow properties not declared by named structs.
    ///
    /// By default, exported object schemas describe exact serialized shapes and
    /// set `additionalProperties` to `false`. Enable this when the schema is
    /// primarily used for deserialization compatible with Serde's default of
    /// ignoring unknown fields.
    ///
    /// This is a default, not an override: an object marked with
    /// `#[serde(deny_unknown_fields)]` stays closed either way, because Serde
    /// itself rejects the extra keys. Synthetic externally-tagged variant
    /// wrappers are also always closed, since they accept exactly one key.
    pub fn allow_additional_properties(mut self, allow: bool) -> Self {
        self.allow_additional_properties = allow;
        self
    }

    /// Annotate numeric schemas with OpenAPI-style `format` values: `int32`
    /// for integers that fit a signed 32-bit value, `int64` for wider ones,
    /// and `float`/`double` for `f32`/`f64`.
    ///
    /// Off by default: `format` is an annotation keyword in JSON Schema, and
    /// the numeric bounds already state the exact range. Generators that map
    /// formats to language types (OpenAPI tooling in particular) can opt in.
    pub fn number_formats(mut self, enabled: bool) -> Self {
        self.number_formats = enabled;
        self
    }

    /// Emit JSON Schema string `format` annotations for well-known named
    /// types, keyed by the same name and module-path identity that
    /// `specta_typescript::semantic`'s default rules match on:
    /// `chrono::DateTime` and `jiff::Timestamp` as `date-time`,
    /// `chrono::NaiveDate` and `jiff::civil::Date` as `date`, `url::Url` as
    /// `uri`, and `uuid::Uuid` as `uuid`. Only types whose wire form
    /// satisfies the format are listed (`chrono::NaiveDateTime` serializes
    /// without an offset, so it carries no format). Off by default so plain
    /// JSON Schema output is unchanged.
    pub fn string_formats(mut self, enabled: bool) -> Self {
        self.string_formats = enabled;
        self
    }

    /// Export the schema document as a pretty-printed JSON string.
    pub fn export(&self, types: &Types, format: impl Format) -> Result<String, Error> {
        let mut value = self.export_value(types, format)?;
        sort_json_keys(&mut value);
        Ok(serde_json::to_string_pretty(&value)?)
    }

    /// Export the schema document as a [`serde_json::Value`].
    pub fn export_value(&self, types: &Types, format: impl Format) -> Result<Value, Error> {
        let roots = types.roots().cloned().collect::<Vec<_>>();
        let types = format
            .map_types(types)
            .map_err(|err| Error::format("type graph formatter failed", err))?;
        let types = types.as_ref();
        let roots = roots
            .iter()
            .map(|root| {
                format
                    .map_type(types, root)
                    .map(Cow::into_owned)
                    .map_err(|err| Error::format("root type formatter failed", err))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let renderer = Renderer::new(
            self.schema_version,
            types,
            self.allow_additional_properties,
            self.number_formats,
            self.string_formats,
        );
        let (definitions, _) = renderer.render_definitions(&roots)?;

        let mut root = Map::new();
        root.insert(
            "$schema".to_string(),
            Value::String(self.schema_version.uri().to_string()),
        );
        if let Some(id) = &self.id {
            root.insert("$id".to_string(), Value::String(id.to_string()));
        }
        if let Some(title) = &self.title {
            root.insert("title".to_string(), Value::String(title.to_string()));
        }
        if let Some(description) = &self.description {
            root.insert(
                "description".to_string(),
                Value::String(description.to_string()),
            );
        }
        if let Some(comment) = &self.comment {
            root.insert("$comment".to_string(), Value::String(comment.to_string()));
        }
        root.insert(
            self.schema_version.definitions_key().to_string(),
            Value::Object(definitions),
        );

        let mut root = Value::Object(root);
        sort_json_keys(&mut root);
        Ok(root)
    }

    /// Export `T` as the document's root schema.
    ///
    /// Unlike [`Self::export_value`], this preserves the concrete registered
    /// root itself, including anonymous collection and tuple types, while
    /// still placing named dependencies in the definitions object.
    pub fn export_type_value<T: Type>(&self, format: impl Format) -> Result<Value, Error> {
        let types = Types::default().register::<T>();
        let roots = types.roots().cloned().collect::<Vec<_>>();
        let mapped = format
            .map_types(&types)
            .map_err(|err| Error::format("type graph formatter failed", err))?;
        let mapped = mapped.as_ref();
        let roots = roots
            .iter()
            .map(|root| {
                format
                    .map_type(mapped, root)
                    .map(Cow::into_owned)
                    .map_err(|err| Error::format("root type formatter failed", err))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let renderer = Renderer::new(
            self.schema_version,
            mapped,
            self.allow_additional_properties,
            self.number_formats,
            self.string_formats,
        );
        let (definitions, mut roots) = renderer.render_definitions(&roots)?;
        let root_schema = roots.pop().unwrap_or(Value::Bool(true));

        let mut document = match root_schema {
            Value::Object(schema) => schema,
            schema => Map::from_iter([("allOf".to_string(), Value::Array(vec![schema]))]),
        };
        if matches!(self.schema_version, SchemaVersion::Draft7)
            && let Some(reference) = document.remove("$ref")
        {
            document.insert(
                "allOf".to_string(),
                Value::Array(vec![Value::Object(Map::from_iter([(
                    "$ref".to_string(),
                    reference,
                )]))]),
            );
        }
        document.insert(
            "$schema".to_string(),
            Value::String(self.schema_version.uri().to_string()),
        );
        if let Some(id) = &self.id {
            document.insert("$id".to_string(), Value::String(id.to_string()));
        }
        if let Some(title) = &self.title {
            document.insert("title".to_string(), Value::String(title.to_string()));
        }
        if let Some(description) = &self.description {
            document.insert(
                "description".to_string(),
                Value::String(description.to_string()),
            );
        }
        if let Some(comment) = &self.comment {
            document.insert("$comment".to_string(), Value::String(comment.to_string()));
        }
        document.insert(
            self.schema_version.definitions_key().to_string(),
            Value::Object(definitions),
        );
        let mut document = Value::Object(document);
        sort_json_keys(&mut document);
        Ok(document)
    }

    /// Export `T` as a pretty-printed root schema document.
    pub fn export_type<T: Type>(&self, format: impl Format) -> Result<String, Error> {
        // `serde_json` key order depends on whether a transitive dependency
        // enables `preserve_order`, so sort before serialising to keep the
        // output stable across feature unification.
        let mut value = self.export_type_value::<T>(format)?;
        sort_json_keys(&mut value);
        serde_json::to_string_pretty(&value).map_err(Error::from)
    }

    /// Export the schema document as a [`serde_json::Value`] with a root `$ref` into the definitions.
    pub fn export_ref_value(
        &self,
        types: &Types,
        format: impl Format,
        definition: impl AsRef<str>,
    ) -> Result<Value, Error> {
        let mut schema = self.export_value(types, format)?;
        if let Value::Object(root) = &mut schema {
            let definition = definition.as_ref();
            let definitions = root
                .get(self.schema_version.definitions_key())
                .and_then(Value::as_object);
            if !definitions.is_some_and(|definitions| definitions.contains_key(definition)) {
                return Err(Error::MissingDefinition {
                    definition: definition.to_string(),
                });
            }
            root.insert(
                "$ref".to_string(),
                Value::String(format!(
                    "#/{}/{}",
                    self.schema_version.definitions_key(),
                    crate::render::encode_ref_token(definition)
                )),
            );
        }

        sort_json_keys(&mut schema);
        Ok(schema)
    }

    /// Export the schema document as a pretty-printed JSON string with a root `$ref` into the definitions.
    pub fn export_ref(
        &self,
        types: &Types,
        format: impl Format,
        definition: impl AsRef<str>,
    ) -> Result<String, Error> {
        let mut value = self.export_ref_value(types, format, definition)?;
        sort_json_keys(&mut value);
        Ok(serde_json::to_string_pretty(&value)?)
    }

    /// Export the schema document to a single JSON file.
    pub fn export_to(
        &self,
        path: impl AsRef<Path>,
        types: &Types,
        format: impl Format,
    ) -> Result<(), Error> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|source| Error::CreateDir {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        std::fs::write(path, self.export(types, format)?).map_err(|source| Error::WriteFile {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(())
    }
}

/// Sorts JSON object keys recursively.
///
/// `serde_json::Map` keeps insertion order when any dependency enables its
/// `preserve_order` feature and sorts keys otherwise. Normalising before
/// serialising keeps the exported text identical either way.
fn sort_json_keys(value: &mut Value) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(sort_json_keys),
        Value::Object(map) => {
            map.values_mut().for_each(sort_json_keys);
            let mut entries = std::mem::take(map).into_iter().collect::<Vec<_>>();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            map.extend(entries);
        }
        _ => {}
    }
}
