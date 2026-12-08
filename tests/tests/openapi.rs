use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use specta::{
    Format, Type, Types,
    datatype::{DataType, Field, NamedDataType, Primitive, Struct},
};
use specta_openapi::{OasVersion, OpenApi, Operation, OutputFormat, SchemaMode};

/// A no-op formatter for a graph with no serde attributes to apply.
struct NoSerdeAttrs;

impl Format for NoSerdeAttrs {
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

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase")]
struct ApiModel<T> {
    /// Stable identifier.
    id: u64,
    value: T,
    optional_value: Option<String>,
    fixed: [u8; 2],
    tuple: (String, bool),
    labels: HashMap<String, i32>,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(tag = "kind", content = "data")]
enum ApiEvent {
    Started,
    Progress { percent: f32 },
    Message(String),
}

#[derive(Type)]
#[specta(collect = false)]
struct UsesGenerics {
    text: ApiModel<String>,
    number: ApiModel<u32>,
    event: ApiEvent,
}

#[derive(Type)]
#[specta(collect = false)]
struct RootWrapper<T> {
    value: T,
}

#[derive(Type)]
#[specta(collect = false)]
struct EventAlias(ApiEvent);

#[derive(Type, PartialEq, Eq, std::hash::Hash)]
#[specta(collect = false)]
struct StringNewtype(String);

#[derive(Type)]
#[specta(collect = false)]
struct ReferencedField {
    /// Event payload documentation.
    #[deprecated]
    event: ApiEvent,
}

#[derive(Type)]
#[specta(collect = false)]
struct StrictTuple((String, bool));

#[derive(Type)]
#[specta(collect = false)]
struct StrictHomogeneousTuple((u8, u8));

#[derive(Type)]
#[specta(collect = false)]
struct StrictMap(HashMap<char, String>);

#[derive(Type)]
#[specta(collect = false)]
struct StringMap(HashMap<String, String>);

#[derive(Type)]
#[specta(collect = false)]
struct NamedStringMap(HashMap<StringNewtype, String>);

#[derive(Type, PartialEq, Eq, std::hash::Hash)]
#[specta(collect = false)]
enum EnumKey {
    A,
    B,
}

#[derive(Type)]
#[specta(collect = false)]
struct EnumMap(HashMap<EnumKey, String>);

#[derive(Type)]
#[specta(collect = false)]
struct StrictUnit;

#[derive(Type)]
#[specta(collect = false)]
struct StrictOptionalPrimitive {
    value: Option<String>,
    nested: Option<Option<String>>,
}

#[derive(Type)]
#[specta(collect = false)]
struct WideIntegers {
    signed: i64,
    unsigned: u64,
}

#[derive(Type)]
#[specta(collect = false)]
struct StrictOptionalReference {
    value: Option<StrictUnit>,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenA {
    a: String,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct FlattenB {
    b: String,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct StrictFlattened {
    #[serde(flatten)]
    a: FlattenA,
    #[serde(flatten)]
    b: FlattenB,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(untagged)]
enum OverlappingUntagged {
    First(u32),
    Second(u32),
}

#[test]
fn openapi_exports_full_type_corpus() {
    let (types, _) = crate::types();

    // OpenAPI 3.1's dialect is full JSON Schema, so the whole corpus exports
    // under the default strict mode with nothing approximated.
    let output = OpenApi::default()
        .title("Specta corpus")
        .version("1.0.0")
        .export(&types, specta_serde::Format)
        .expect("the shared type corpus should be representable in OpenAPI 3.1");
    let document: serde_json::Value =
        serde_json::from_str(&output).expect("output should be a valid OpenAPI document");
    assert_eq!(document["openapi"], "3.1.0");
    assert!(
        document["components"]["schemas"]
            .as_object()
            .expect("components should exist")
            .len()
            > 20
    );

    // OpenAPI 3.0's restricted dialect still carries the corpus in
    // compatible mode.
    let output = OpenApi::default()
        .title("Specta corpus")
        .version("1.0.0")
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Compatible)
        .export(&types, specta_serde::Format)
        .expect("the shared type corpus should be representable in OpenAPI 3.0");
    let document: serde_json::Value =
        serde_json::from_str(&output).expect("output should be a valid OpenAPI document");
    assert_eq!(document["openapi"], "3.0.3");
}

#[test]
fn openapi_exports_serde_phases() {
    let (mut types, _) = crate::types_phased();
    let (unified, _) = crate::types();
    types.extend(&unified);

    let output = OpenApi::default()
        .schema_mode(SchemaMode::Compatible)
        .export(&types, specta_serde::PhasesFormat)
        .expect("serialize and deserialize phase types should be representable in OpenAPI");
    let document: serde_json::Value =
        serde_json::from_str(&output).expect("phase output should be valid OpenAPI");
    let schemas = document["components"]["schemas"]
        .as_object()
        .expect("components should exist");
    assert!(schemas.keys().any(|name| name.contains("Serialize")));
    assert!(schemas.keys().any(|name| name.contains("Deserialize")));
}

#[test]
fn openapi_preserves_shapes_metadata_and_generics() {
    let types = Types::default()
        .register::<UsesGenerics>()
        .register::<EventAlias>()
        .register::<StringNewtype>()
        .register::<ReferencedField>()
        .register::<OverlappingUntagged>();
    let document = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Compatible)
        .export_document(&types, specta_serde::Format)
        .expect("representative shapes should export");
    let value = document;
    let schemas = &value["components"]["schemas"];

    assert_eq!(
        schemas["ApiModel_String"]["properties"]["id"]["type"],
        "integer"
    );
    assert_eq!(
        schemas["ApiModel_String"]["properties"]["id"]["description"]
            .as_str()
            .map(str::trim),
        Some("Stable identifier.")
    );
    assert_eq!(
        schemas["ApiModel_String"]["properties"]["optionalValue"]["nullable"],
        true
    );
    assert_eq!(
        schemas["ApiModel_String"]["properties"]["fixed"]["minItems"],
        2
    );
    assert!(schemas.get("ApiModel_String").is_some());
    assert!(schemas.get("ApiModel_u32").is_some());
    assert!(schemas.get("ApiModel").is_none());
    assert_eq!(
        schemas["ApiEvent"]["oneOf"].as_array().map(Vec::len),
        Some(3)
    );
    assert_eq!(schemas["StringNewtype"]["type"], "string");
    assert_eq!(
        schemas["EventAlias"]["allOf"][0]["$ref"],
        "#/components/schemas/ApiEvent"
    );
    let referenced = &schemas["ReferencedField"]["properties"]["event"];
    assert_eq!(
        referenced["allOf"][0]["$ref"],
        "#/components/schemas/ApiEvent"
    );
    assert_eq!(
        referenced["description"].as_str().map(str::trim),
        Some("Event payload documentation.")
    );
    assert_eq!(referenced["deprecated"], true);
    assert_eq!(
        schemas["OverlappingUntagged"]["anyOf"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    insta::assert_snapshot!(
        "openapi-representative-shapes",
        serde_json::to_string_pretty(&value).expect("snapshot value should serialize")
    );

    // The same shapes under the default 3.1 dialect, where JSON Schema
    // keywords survive verbatim and strict mode has nothing to reject.
    let document = OpenApi::default()
        .export_document(&types, specta_serde::Format)
        .expect("representative shapes should export as OpenAPI 3.1");
    assert_eq!(document["openapi"], "3.1.0");
    let schemas = &document["components"]["schemas"];
    assert!(
        schemas["ApiModel_String"]["properties"]["optionalValue"]
            .get("nullable")
            .is_none(),
        "3.1 has no `nullable` keyword"
    );
    insta::assert_snapshot!(
        "openapi-representative-shapes-3-1",
        serde_json::to_string_pretty(&document).expect("snapshot value should serialize")
    );
}

#[test]
fn openapi_materializes_directly_registered_generic_root() {
    let document = OpenApi::default()
        .export_document(
            &Types::default().register::<RootWrapper<String>>(),
            specta_serde::Format,
        )
        .expect("a directly registered concrete generic should export");
    let value = document;

    assert_eq!(
        value["components"]["schemas"]["RootWrapper_String"]["properties"]["value"]["type"],
        "string"
    );
    assert!(value["components"]["schemas"].get("RootWrapper").is_none());
}

#[test]
fn openapi_strict_mode_rejects_lossy_openapi_3_shapes() {
    let optional = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .export_document(
            &Types::default().register::<StrictOptionalPrimitive>(),
            specta_serde::Format,
        )
        .expect("strict mode should represent nullable primitive fields exactly");
    assert_eq!(
        optional["components"]["schemas"]["StrictOptionalPrimitive"]["properties"]["value"]["type"],
        "string"
    );
    assert_eq!(
        optional["components"]["schemas"]["StrictOptionalPrimitive"]["properties"]["value"]["nullable"],
        true
    );
    assert_eq!(
        optional["components"]["schemas"]["StrictOptionalPrimitive"]["properties"]["nested"]["type"],
        "string"
    );
    assert_eq!(
        optional["components"]["schemas"]["StrictOptionalPrimitive"]["properties"]["nested"]["nullable"],
        true
    );

    let homogeneous = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .export_document(
            &Types::default().register::<StrictHomogeneousTuple>(),
            specta_serde::Format,
        )
        .expect("strict mode should represent homogeneous fixed tuples exactly");
    let homogeneous = &homogeneous["components"]["schemas"]["StrictHomogeneousTuple"];
    assert_eq!(homogeneous["items"]["type"], "integer");
    assert_eq!(homogeneous["minItems"], 2);
    assert_eq!(homogeneous["maxItems"], 2);

    OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .export(
            &Types::default().register::<StringMap>(),
            specta_serde::Format,
        )
        .expect("ordinary string-key maps are exactly representable");
    OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .export(
            &Types::default().register::<NamedStringMap>(),
            specta_serde::Format,
        )
        .expect("transparent string-newtype map keys are exactly representable");

    let error = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Strict)
        .export(
            &Types::default().register::<StrictTuple>(),
            specta_serde::Format,
        )
        .expect_err("OpenAPI 3.0 cannot represent positional tuples exactly");
    assert!(
        error
            .to_string()
            .contains("heterogeneous positional tuples")
    );

    let compatible = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Compatible)
        .export_document(
            &Types::default().register::<StrictTuple>(),
            specta_serde::Format,
        )
        .expect("compatible mode should preserve tuple detail in an extension");
    assert_eq!(
        compatible["components"]["schemas"]["StrictTuple"]["x-specta-prefix-items"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );

    let map_error = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Strict)
        .export(
            &Types::default().register::<StrictMap>(),
            specta_serde::Format,
        )
        .expect_err("OpenAPI 3.0 cannot represent propertyNames");
    assert!(map_error.to_string().contains("constrained map keys"));

    let enum_map = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Compatible)
        .export_document(
            &Types::default().register::<EnumMap>(),
            specta_serde::Format,
        )
        .expect("compatible mode should preserve enum-key constraints");
    assert_eq!(
        enum_map["components"]["schemas"]["EnumMap"]["x-specta-property-names"]["$ref"],
        "#/components/schemas/EnumKey"
    );

    let null_error = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .export(
            &Types::default().register::<StrictUnit>(),
            specta_serde::Format,
        )
        .expect_err("OpenAPI 3.0 cannot represent a null-only type");
    assert!(null_error.to_string().contains("null-only types"));

    let compatible_unit = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Compatible)
        .export_document(
            &Types::default().register::<StrictUnit>(),
            specta_serde::Format,
        )
        .expect("compatible mode should emit a legal nullable approximation");
    let compatible_unit = &compatible_unit["components"]["schemas"]["StrictUnit"];
    assert_eq!(compatible_unit["type"], "object");
    assert_eq!(compatible_unit["nullable"], true);
    assert_eq!(compatible_unit["maxProperties"], 0);
    assert_eq!(compatible_unit["additionalProperties"], false);
    assert_eq!(compatible_unit["x-specta-type"], "null");

    let flattened = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .export_document(
            &Types::default().register::<StrictFlattened>(),
            specta_serde::Format,
        )
        .expect("mergeable flattened objects are represented exactly");
    let flattened = &flattened["components"]["schemas"]["StrictFlattened"];
    assert_eq!(flattened["additionalProperties"], false);
    assert!(flattened["properties"].get("a").is_some());
    assert!(flattened["properties"].get("b").is_some());

    // `Option<T>` over a named type is the most common shape strict mode rejects: OpenAPI 3.0
    // cannot mark a `$ref` nullable.
    let reference_error = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .export_document(
            &Types::default().register::<StrictOptionalReference>(),
            specta_serde::Format,
        )
        .expect_err("OpenAPI 3.0 cannot represent a nullable reference exactly");
    assert!(
        reference_error
            .to_string()
            .contains("nullable references or composed schemas")
    );
    let compatible_reference = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Compatible)
        .export_document(
            &Types::default().register::<StrictOptionalReference>(),
            specta_serde::Format,
        )
        .expect("compatible mode should approximate a nullable reference");
    assert!(
        compatible_reference["components"]["schemas"]["StrictOptionalReference"]["properties"]
            ["value"]
            .get("x-specta-nullable")
            .is_some()
    );

    // Strict is the default, so every rejection names both ways out: the
    // compatible approximation and the dialect that expresses the shape.
    for error in [&error, &map_error, &null_error, &reference_error] {
        assert!(
            error.to_string().contains("SchemaMode::Compatible"),
            "strict-mode error should point at the escape hatch: {error}"
        );
        assert!(
            error.to_string().contains("OasVersion::V3_1"),
            "strict-mode error should point at the 3.1 dialect: {error}"
        );
    }
}

/// Under the default OpenAPI 3.1 dialect the JSON Schema keywords survive
/// verbatim, so every shape strict mode rejects for 3.0 exports untouched.
#[test]
fn openapi_3_1_preserves_json_schema_shapes() {
    let unit = OpenApi::default()
        .export_document(
            &Types::default().register::<StrictUnit>(),
            specta_serde::Format,
        )
        .expect("a null-only type is a legal 3.1 schema");
    let unit = &unit["components"]["schemas"]["StrictUnit"];
    assert_eq!(unit["type"], "null");
    assert!(unit.get("nullable").is_none());
    assert!(unit.get("x-specta-type").is_none());

    let reference = OpenApi::default()
        .export_document(
            &Types::default().register::<StrictOptionalReference>(),
            specta_serde::Format,
        )
        .expect("a nullable reference is a legal 3.1 schema");
    let value =
        &reference["components"]["schemas"]["StrictOptionalReference"]["properties"]["value"];
    let members = value["anyOf"]
        .as_array()
        .expect("Option<Named> should stay a union");
    assert!(
        members
            .iter()
            .any(|member| member["type"] == "null" || member.get("type").is_none()),
        "the null branch should survive: {value}"
    );
    assert!(value.get("nullable").is_none());
    assert!(value.get("x-specta-nullable").is_none());

    let tuple = OpenApi::default()
        .export_document(
            &Types::default().register::<StrictTuple>(),
            specta_serde::Format,
        )
        .expect("a heterogeneous tuple is a legal 3.1 schema");
    let tuple = &tuple["components"]["schemas"]["StrictTuple"];
    assert_eq!(tuple["prefixItems"].as_array().map(Vec::len), Some(2));
    assert!(tuple.get("x-specta-prefix-items").is_none());

    let map = OpenApi::default()
        .export_document(
            &Types::default().register::<StrictMap>(),
            specta_serde::Format,
        )
        .expect("constrained map keys are a legal 3.1 schema");
    let map = &map["components"]["schemas"]["StrictMap"];
    assert!(map.get("propertyNames").is_some());
    assert!(map.get("x-specta-property-names").is_none());

    let enum_map = OpenApi::default()
        .export_document(
            &Types::default().register::<EnumMap>(),
            specta_serde::Format,
        )
        .expect("enum-keyed maps are a legal 3.1 schema");
    assert_eq!(
        enum_map["components"]["schemas"]["EnumMap"]["propertyNames"]["$ref"],
        "#/components/schemas/EnumKey"
    );
}

/// Signed 64-bit bounds are stated exactly; bounds beyond that range are
/// carried in extensions in every dialect and mode, because mainstream
/// generators parse bounds into signed 64-bit integers and silently wrap
/// anything wider.
#[test]
fn openapi_carries_wide_integer_bounds_in_extensions() {
    let types = Types::default().register::<WideIntegers>();
    for version in [OasVersion::V3_0, OasVersion::V3_1] {
        for mode in [SchemaMode::Strict, SchemaMode::Compatible] {
            let document = OpenApi::default()
                .oas_version(version)
                .schema_mode(mode)
                .export_document(&types, specta_serde::Format)
                .expect("wide integer bounds should always export");
            let properties = &document["components"]["schemas"]["WideIntegers"]["properties"];

            assert_eq!(properties["signed"]["maximum"], i64::MAX);
            assert_eq!(properties["signed"]["minimum"], i64::MIN);
            assert!(properties["signed"].get("x-specta-maximum").is_none());
            assert!(properties["unsigned"].get("maximum").is_none());
            assert_eq!(properties["unsigned"]["x-specta-maximum"], u64::MAX);
            assert_eq!(properties["unsigned"]["minimum"], 0.0);
        }
    }
}

#[test]
fn openapi_rejects_component_name_collisions() {
    let mut types = Types::default();
    {
        let mut ndt = NamedDataType::new("A-B");
        ndt.ty = Some(DataType::Primitive(Primitive::str));
        types.declare(ndt)
    };
    {
        let mut ndt = NamedDataType::new("A_B");
        ndt.ty = Some(DataType::Primitive(Primitive::bool));
        types.declare(ndt)
    };

    let error = OpenApi::default()
        .export(&types, specta_serde::Format)
        .expect_err("sanitized component names must not overwrite each other");
    assert!(error.to_string().contains("definition name collision"));
}

#[test]
fn openapi_sanitizes_escaped_definition_names_and_rewrites_refs() {
    let mut types = Types::default();
    let escaped = {
        let mut ndt = NamedDataType::new("A/B~%#é");
        ndt.ty = Some(DataType::Primitive(Primitive::str));
        types.declare(ndt)
    };
    {
        let mut ndt = NamedDataType::new("EscapedHolder");
        ndt.ty = Some(
            Struct::named()
                .field("value", Field::new(escaped.reference(vec![]).into()))
                .build(),
        );
        types.declare(ndt)
    };

    let document = OpenApi::default()
        .export_document(&types, specta_serde::Format)
        .unwrap();
    let document = serde_json::to_value(document).unwrap();
    let schemas = &document["components"]["schemas"];
    assert!(schemas.get("A_B").is_some());
    assert_eq!(
        schemas["EscapedHolder"]["properties"]["value"]["$ref"],
        "#/components/schemas/A_B"
    );
}

#[test]
fn openapi_supports_yaml_export_to_and_document_merging() {
    let types = Types::default().register::<UsesGenerics>();
    let exporter = OpenApi::default()
        .schema_mode(SchemaMode::Compatible)
        .output_format(OutputFormat::Yaml);
    let yaml = exporter
        .export(&types, specta_serde::Format)
        .expect("YAML export should succeed");
    let parsed: serde_json::Value =
        serde_yaml::from_str(&yaml).expect("YAML should be a valid OpenAPI document");
    assert_eq!(parsed["openapi"], "3.1.0");

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("openapi")
        .join("document.yaml");
    exporter
        .export_to(&path, &types, specta_serde::Format)
        .expect("export_to should create parent directories");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), yaml);
    std::fs::remove_file(path).unwrap();

    let mut document = serde_json::json!({});
    exporter
        .add_to_document(&mut document, &types, specta_serde::Format)
        .expect("components should merge into an empty document");
    assert!(
        exporter
            .add_to_document(&mut document, &types, specta_serde::Format)
            .is_err(),
        "duplicate component names should never be overwritten"
    );
}

#[derive(Type)]
#[specta(collect = false)]
struct Recipe {
    slug: String,
}

#[derive(Type)]
#[specta(collect = false)]
struct NewRecipe {
    slug: String,
}

#[derive(Type)]
#[specta(collect = false)]
struct ApiError {
    message: String,
}

#[derive(Type)]
#[specta(collect = false)]
struct Wrapper<T> {
    value: T,
}

mod other {
    use specta::Type;

    // Same name as the outer `Recipe`, which is what makes the exporter disambiguate both by
    // module path.
    #[derive(Type)]
    #[specta(collect = false)]
    pub struct Recipe {
        pub id: u32,
    }
}

fn recipe_types() -> Types {
    Types::default()
        .register::<Recipe>()
        .register::<NewRecipe>()
        .register::<ApiError>()
}

#[test]
fn openapi_exports_operations_into_paths() {
    let document = OpenApi::default()
        .operation(
            Operation::get("/recipes/{slug}")
                .summary("Fetch one recipe")
                .operation_id("getRecipe")
                .tag("recipes")
                .path_param::<String>("slug")
                .response::<Recipe>(200, "The recipe")
                .response::<ApiError>(404, "No such recipe"),
        )
        .operation(
            Operation::post("/recipes")
                .request_body::<NewRecipe>()
                .response::<Recipe>(201, "The created recipe")
                .empty_response(204, "Nothing to do"),
        )
        .export_document(&recipe_types(), specta_serde::Format)
        .expect("operations should export");
    let value = document;

    let get = &value["paths"]["/recipes/{slug}"]["get"];
    assert_eq!(get["summary"], "Fetch one recipe");
    assert_eq!(get["operationId"], "getRecipe");
    assert_eq!(get["tags"][0], "recipes");
    assert_eq!(get["parameters"][0]["name"], "slug");
    assert_eq!(get["parameters"][0]["in"], "path");
    assert_eq!(get["parameters"][0]["required"], true);
    assert_eq!(
        get["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Recipe"
    );
    assert_eq!(
        get["responses"]["404"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ApiError"
    );

    let post = &value["paths"]["/recipes"]["post"];
    assert_eq!(
        post["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/NewRecipe"
    );
    assert_eq!(
        post["responses"]["201"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Recipe"
    );
    // A response with no body carries no content at all.
    assert!(post["responses"]["204"].get("content").is_none());

    // Every `$ref` an operation emits resolves to a component that was exported.
    let schemas = value["components"]["schemas"].as_object().unwrap();
    for reference in collect_refs(&value["paths"]) {
        let name = reference.trim_start_matches("#/components/schemas/");
        assert!(
            schemas.contains_key(name),
            "operation $ref {reference:?} does not resolve"
        );
    }
}

fn collect_refs(value: &serde_json::Value) -> Vec<String> {
    let mut refs = Vec::new();
    fn walk(value: &serde_json::Value, refs: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    match (key.as_str(), value.as_str()) {
                        ("$ref", Some(reference)) => refs.push(reference.to_string()),
                        _ => walk(value, refs),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|item| walk(item, refs)),
            _ => {}
        }
    }
    walk(value, &mut refs);
    refs
}

/// Operation names are resolved by reproducing the JSON Schema exporter's naming, which
/// disambiguates by module path only when two definitions share a name. This pins the reproduction
/// against the real thing for both the plain and the disambiguated case.
#[test]
fn openapi_resolves_operations_against_disambiguated_component_names() {
    let types = Types::default()
        .register::<Recipe>()
        .register::<other::Recipe>();

    let document = OpenApi::default()
        .operation(Operation::get("/a").response::<Recipe>(200, "outer"))
        .operation(Operation::get("/b").response::<other::Recipe>(200, "inner"))
        .export_document(&types, specta_serde::Format)
        .expect("colliding names should still resolve");
    let value = document;

    let schemas = value["components"]["schemas"].as_object().unwrap();
    let refs = collect_refs(&value["paths"]);
    assert_eq!(refs.len(), 2);
    for reference in &refs {
        let name = reference.trim_start_matches("#/components/schemas/");
        assert!(
            schemas.contains_key(name),
            "disambiguated $ref {reference:?} does not resolve"
        );
    }
    // Both were disambiguated, so the two operations cannot have landed on one component.
    assert_ne!(refs[0], refs[1]);
}

#[test]
fn openapi_rejects_operations_it_cannot_resolve() {
    // A type absent from the exported collection.
    let unregistered = OpenApi::default()
        .operation(Operation::get("/a").response::<Recipe>(200, "ok"))
        .export_document(
            &Types::default().register::<ApiError>(),
            specta_serde::Format,
        )
        .expect_err("an unexported type must not produce a dangling $ref");
    assert!(unregistered.to_string().contains("Recipe"));

    // The same method and path twice.
    let duplicate = OpenApi::default()
        .operation(Operation::get("/a").response::<Recipe>(200, "ok"))
        .operation(Operation::get("/a").response::<Recipe>(200, "ok"))
        .export_document(&recipe_types(), specta_serde::Format)
        .expect_err("one method and path describes one operation");
    assert!(duplicate.to_string().contains("duplicate operation"));

    // An operation that says nothing about what it returns.
    let empty = OpenApi::default()
        .operation(Operation::get("/a"))
        .export_document(&recipe_types(), specta_serde::Format)
        .expect_err("an operation must declare at least one response");
    assert!(empty.to_string().contains("declares no responses"));
}

/// Generic instantiations are exported one component per instantiation, with the arguments folded
/// into the name and then sanitised. Operations resolve to those components by asking the exporter
/// rather than reproducing the naming, so an `ApiResponse<T>`-shaped API is describable.
#[test]
fn openapi_resolves_generic_operation_types() {
    let types = Types::default()
        .register::<Wrapper<String>>()
        .register::<Wrapper<Recipe>>();

    let document = OpenApi::default()
        .operation(Operation::get("/text").response::<Wrapper<String>>(200, "wrapped text"))
        .operation(Operation::get("/recipe").response::<Wrapper<Recipe>>(200, "wrapped recipe"))
        .export_document(&types, specta_serde::Format)
        .expect("generic instantiations should resolve");
    let value = document;

    // Each instantiation is its own component, so the two operations must not collapse onto one.
    let text =
        value["paths"]["/text"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]
            ["$ref"]
            .as_str()
            .unwrap()
            .to_string();
    let recipe = value["paths"]["/recipe"]["get"]["responses"]["200"]["content"]
        ["application/json"]["schema"]["$ref"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(text, recipe);

    let schemas = value["components"]["schemas"].as_object().unwrap();
    for reference in [&text, &recipe] {
        let name = reference.trim_start_matches("#/components/schemas/");
        assert!(
            schemas.contains_key(name),
            "generic $ref {reference:?} does not resolve"
        );
    }
}

/// The probe used to ask the exporter for component names must not appear in the output, nor change
/// what the document would otherwise contain.
#[test]
fn openapi_resolution_probe_does_not_leak_into_the_document() {
    let types = recipe_types();
    let with_operations = OpenApi::default()
        .operation(Operation::get("/recipes/{slug}").response::<Recipe>(200, "The recipe"))
        .export_document(&types, specta_serde::Format)
        .expect("operations should export");
    let without_operations = OpenApi::default()
        .export_document(&types, specta_serde::Format)
        .expect("types should export");

    let components = &with_operations["components"];
    assert!(
        components["schemas"]
            .as_object()
            .unwrap()
            .keys()
            .all(|name| !name.contains("probe")),
        "the probe leaked into the components"
    );
    assert_eq!(
        components, &without_operations["components"],
        "describing operations changed the exported components"
    );
}

#[derive(Type)]
#[specta(collect = false, inline)]
struct InlinedBody {
    value: String,
}

/// A type is a component only when the exporter gives it one. An `#[specta(inline)]` type is
/// written out at its use site instead, so an operation carries its schema rather than a `$ref` to
/// a component that was never exported.
#[test]
fn openapi_inlines_operation_types_that_have_no_component() {
    let document = OpenApi::default()
        .operation(Operation::get("/inlined").response::<InlinedBody>(200, "inlined"))
        .export_document(
            &Types::default().register::<InlinedBody>(),
            specta_serde::Format,
        )
        .expect("an inlined type should be written in place");
    let value = document;

    let schema = &value["paths"]["/inlined"]["get"]["responses"]["200"]["content"]["application/json"]
        ["schema"];
    assert!(
        schema.get("$ref").is_none(),
        "inlined types have no component to reference"
    );
    assert_eq!(schema["properties"]["value"]["type"], "string");
}

/// Parameters carry the schema of whatever the extractor parses the segment into, so `/users/{id}`
/// served by a `Path<u32>` exports as an integer rather than as text.
#[test]
fn openapi_types_parameters_from_their_extracted_type() {
    let document = OpenApi::default()
        .operation(
            Operation::get("/users/{id}")
                .path_param::<u32>("id")
                .query_param::<String>("q")
                .response::<Recipe>(200, "ok"),
        )
        .export_document(&recipe_types(), specta_serde::Format)
        .expect("typed parameters should export");
    let value = document;
    let parameters = &value["paths"]["/users/{id}"]["get"]["parameters"];

    assert_eq!(parameters[0]["name"], "id");
    assert_eq!(parameters[0]["in"], "path");
    assert_eq!(parameters[0]["required"], true);
    assert_eq!(parameters[0]["schema"]["type"], "integer");
    assert_eq!(parameters[0]["schema"]["maximum"], u32::MAX);

    assert_eq!(parameters[1]["name"], "q");
    assert_eq!(parameters[1]["in"], "query");
    assert_eq!(parameters[1]["schema"]["type"], "string");
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename_all = "snake_case")]
enum PlainStringEnum {
    /// Automatic per-location blend.
    Auto,
    Gfs,
    Ecmwf,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct NumericFormats {
    small: u16,
    lead: u32,
    wide: i64,
    ratio: f32,
    value: f64,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct ProblemBody {
    title: String,
}

/// Numeric schemas carry OpenAPI formats, and plain string enums render in
/// the compact `type: string, enum: [...]` form with variant docs retained in
/// an extension.
#[test]
fn numeric_formats_and_compact_string_enums() {
    let types = Types::default()
        .register::<NumericFormats>()
        .register::<PlainStringEnum>();
    let document = OpenApi::default()
        .export_document(&types, specta_serde::Format)
        .unwrap();
    let schemas = &document["components"]["schemas"];

    let numeric = &schemas["NumericFormats"]["properties"];
    assert_eq!(numeric["small"]["format"], "int32");
    assert_eq!(numeric["lead"]["format"], "int64");
    assert_eq!(numeric["wide"]["format"], "int64");
    assert_eq!(numeric["ratio"]["format"], "float");
    assert_eq!(numeric["value"]["format"], "double");

    let string_enum = &schemas["PlainStringEnum"];
    assert_eq!(string_enum["type"], "string");
    assert_eq!(
        string_enum["enum"],
        serde_json::json!(["auto", "gfs", "ecmwf"])
    );
    assert!(string_enum.get("oneOf").is_none());
    assert_eq!(
        string_enum["x-specta-enum-descriptions"]["auto"],
        "Automatic per-location blend."
    );
}

/// Internally and adjacently tagged enums give each variant its own component
/// and add a `discriminator`, so generators emit one type per variant.
#[test]
fn tagged_enums_get_a_component_per_variant_and_a_discriminator() {
    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum Shape {
        Circle { radius: f64 },
        Labels(HashMap<String, String>),
    }

    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false)]
    enum ExternallyTagged {
        Circle { radius: f64 },
    }

    let types = Types::default()
        .register::<Shape>()
        .register::<ApiEvent>()
        .register::<ExternallyTagged>();
    for version in [OasVersion::V3_1, OasVersion::V3_0] {
        let document = OpenApi::default()
            .oas_version(version)
            .schema_mode(SchemaMode::Compatible)
            .export_document(&types, specta_serde::Format)
            .expect("tagged enums should export");
        let schemas = &document["components"]["schemas"];

        assert_eq!(
            schemas["Shape"]["discriminator"],
            serde_json::json!({
                "propertyName": "type",
                "mapping": {
                    "Circle": "#/components/schemas/Shape_Circle",
                    "Labels": "#/components/schemas/Shape_Labels",
                },
            })
        );
        assert_eq!(
            schemas["Shape"]["oneOf"],
            serde_json::json!([
                { "$ref": "#/components/schemas/Shape_Circle" },
                { "$ref": "#/components/schemas/Shape_Labels" },
            ])
        );
        assert_eq!(
            schemas["Shape_Circle"]["required"],
            serde_json::json!(["type", "radius"])
        );
        // A tagged map variant keeps its tag inside `allOf`.
        assert!(schemas["Shape_Labels"]["allOf"].is_array());
        assert_eq!(schemas["ApiEvent"]["discriminator"]["propertyName"], "kind");
        assert!(schemas["ExternallyTagged"].get("discriminator").is_none());
    }
}

/// A tagged enum keeps its inline arms when a variant's component name is
/// already taken.
#[test]
fn tagged_enum_keeps_inline_arms_when_a_variant_name_is_taken() {
    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false)]
    #[serde(tag = "type")]
    enum Shape {
        Circle { radius: f64 },
    }

    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false)]
    #[serde(rename = "Shape_Circle")]
    struct Collider {
        radius: f64,
    }

    let types = Types::default().register::<Shape>().register::<Collider>();
    let document = OpenApi::default()
        .export_document(&types, specta_serde::Format)
        .expect("tagged enums should export");
    let shape = &document["components"]["schemas"]["Shape"];

    assert!(shape.get("discriminator").is_none());
    assert!(shape["oneOf"][0].get("$ref").is_none());
}

/// The `Param` builder covers what the bare conveniences cannot: required
/// query parameters, descriptions, and example values.
#[test]
fn parameters_carry_required_description_and_example() {
    use specta_openapi::Param;

    let types = Types::default().register::<ProblemBody>();
    let document = OpenApi::default()
        .operation(
            Operation::get("/v1/weather/forecast")
                .parameter(
                    Param::query::<f64>("lat")
                        .required()
                        .description("Latitude, WGS84 degrees, -90 to 90")
                        .example(serde_json::json!(35.0)),
                )
                .query_param::<u32>("horizon_hours")
                .response::<ProblemBody>(200, "ok"),
        )
        .export_document(&types, specta_serde::Format)
        .unwrap();
    let parameters = &document["paths"]["/v1/weather/forecast"]["get"]["parameters"];

    assert_eq!(parameters[0]["name"], "lat");
    assert_eq!(parameters[0]["required"], true);
    assert_eq!(
        parameters[0]["description"],
        "Latitude, WGS84 degrees, -90 to 90"
    );
    assert_eq!(parameters[0]["example"], 35.0);
    assert_eq!(parameters[0]["schema"]["format"], "double");

    // The bare convenience stays optional (`required: false` is the spec
    // default and is omitted) with no annotations.
    assert_eq!(parameters[1]["name"], "horizon_hours");
    assert_ne!(parameters[1]["required"], serde_json::json!(true));
    assert!(parameters[1].get("example").is_none());
}

/// A request-body example is a real value of the body type, so the compiler
/// keeps it true to the schema and serde keeps it true to the wire: the
/// emitted example carries the type's serde renames, not the Rust field names.
#[test]
fn request_body_examples_are_typed_values() {
    #[derive(Type, Serialize)]
    #[specta(collect = false)]
    #[serde(rename_all = "camelCase")]
    struct SignupRequest {
        email_address: String,
    }

    let document = OpenApi::default()
        .operation(
            Operation::post("/v1/accounts")
                .request_body_with_example(SignupRequest {
                    email_address: "trader@example.com".into(),
                })
                .response::<SignupRequest>(201, "Created"),
        )
        .export_document(
            &Types::default().register::<SignupRequest>(),
            specta_serde::Format,
        )
        .expect("typed body examples should export");

    let media =
        &document["paths"]["/v1/accounts"]["post"]["requestBody"]["content"]["application/json"];
    assert_eq!(media["example"]["emailAddress"], "trader@example.com");
    assert_eq!(
        media["schema"]["$ref"],
        "#/components/schemas/SignupRequest"
    );

    // A body declared without an example carries none.
    let bare = OpenApi::default()
        .operation(
            Operation::post("/v1/accounts")
                .request_body::<SignupRequest>()
                .response::<SignupRequest>(201, "Created"),
        )
        .export_document(
            &Types::default().register::<SignupRequest>(),
            specta_serde::Format,
        )
        .expect("bare bodies should export");
    assert!(
        bare["paths"]["/v1/accounts"]["post"]["requestBody"]["content"]["application/json"]
            .get("example")
            .is_none()
    );

    // Replacing the body must also discard an example belonging to the old
    // type; otherwise the document pairs a valid example with the wrong schema.
    let replaced = OpenApi::default()
        .operation(
            Operation::post("/v1/accounts")
                .request_body_with_example("old".to_owned())
                .request_body::<bool>()
                .response::<SignupRequest>(201, "Created"),
        )
        .export_document(
            &Types::default().register::<SignupRequest>(),
            specta_serde::Format,
        )
        .expect("replaced bodies should export");
    let media =
        &replaced["paths"]["/v1/accounts"]["post"]["requestBody"]["content"]["application/json"];
    assert_eq!(media["schema"]["type"], "boolean");
    assert!(media.get("example").is_none());
}

/// Error responses can be served as `application/problem+json`, security
/// schemes register on the document, and operations state their security
/// alternatives, the anonymous option included.
#[test]
fn content_types_security_and_document_metadata() {
    let types = Types::default().register::<ProblemBody>();
    let document = OpenApi::default()
        .title("Orrery API")
        .version("1.0.0")
        .server_described("https://api.orr.sh", "Production")
        .contact("Orrery", "https://orreryhq.com")
        .license_spdx("Apache-2.0", "Apache-2.0")
        .tag("weather", "Weather intelligence")
        .bearer_security_scheme("api_key", "opaque")
        .operation(
            Operation::get("/v1/me")
                .tag("weather")
                .response::<ProblemBody>(200, "ok")
                .response_as::<ProblemBody>(
                    401,
                    "Missing or unknown key",
                    "application/problem+json",
                )
                .security([("api_key", Vec::new())])
                .security_optional(),
        )
        .export_document(&types, specta_serde::Format)
        .unwrap();
    let json = document;

    assert_eq!(json["servers"][0]["url"], "https://api.orr.sh");
    assert_eq!(json["servers"][0]["description"], "Production");
    assert_eq!(json["info"]["contact"]["name"], "Orrery");
    assert_eq!(json["info"]["license"]["identifier"], "Apache-2.0");
    assert_eq!(json["tags"][0]["description"], "Weather intelligence");
    assert_eq!(
        json["components"]["securitySchemes"]["api_key"]["scheme"],
        "bearer"
    );

    let operation = &json["paths"]["/v1/me"]["get"];
    assert!(operation["responses"]["200"]["content"]["application/json"].is_object());
    assert!(operation["responses"]["401"]["content"]["application/problem+json"].is_object());
    assert_eq!(
        operation["security"],
        serde_json::json!([{ "api_key": [] }, {}])
    );
}

/// Every emitted document validates against the official OAS meta-schema for
/// its declared version, vendored from spec.openapis.org (the 3.0 line's
/// 2024-10-18 iteration and the 3.1 line's 2025-11-23 iteration; per the
/// spec, the latest iteration within a minor line covers all its patches).
#[test]
fn openapi_documents_validate_against_the_official_meta_schemas() {
    let meta_31: serde_json::Value =
        serde_json::from_str(include_str!("../schemas/openapi-3.1-2025-11-23.json"))
            .expect("vendored 3.1 meta-schema parses");
    let meta_30: serde_json::Value =
        serde_json::from_str(include_str!("../schemas/openapi-3.0-2024-10-18.json"))
            .expect("vendored 3.0 meta-schema parses");
    // The base 3.1 meta-schema deliberately skips Schema Object validation;
    // schema-base pins the OAS dialect so schemas are deep-validated too. Its
    // reference chain (the base meta and the dialect meta) is vendored beside
    // it and registered under the canonical URIs.
    let mut meta_31_schema_base: serde_json::Value = serde_json::from_str(include_str!(
        "../schemas/openapi-3.1-schema-base-2025-11-23.json"
    ))
    .expect("vendored 3.1 schema-base meta parses");
    // The validator loses schema-base's lexical base URI when resolving its
    // two same-document pointers from inside the dynamic scope. Both point at
    // `$defs/dialect`, a one-line const, so inline it: identical semantics,
    // vendored bytes untouched.
    let dialect_const = meta_31_schema_base["$defs"]["dialect"].clone();
    fn inline_dialect_pointer(value: &mut serde_json::Value, replacement: &serde_json::Value) {
        match value {
            serde_json::Value::Object(object) => {
                if object.get("$ref").and_then(serde_json::Value::as_str) == Some("#/$defs/dialect")
                {
                    *value = replacement.clone();
                    return;
                }
                for child in object.values_mut() {
                    inline_dialect_pointer(child, replacement);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    inline_dialect_pointer(item, replacement);
                }
            }
            _ => {}
        }
    }
    inline_dialect_pointer(&mut meta_31_schema_base, &dialect_const);
    let meta_31_dialect: serde_json::Value = serde_json::from_str(include_str!(
        "../schemas/openapi-3.1-dialect-2024-11-10.json"
    ))
    .expect("vendored 3.1 dialect meta parses");
    let meta_31_vocabulary: serde_json::Value =
        serde_json::from_str(include_str!("../schemas/openapi-3.1-meta-2024-11-10.json"))
            .expect("vendored 3.1 vocabulary meta parses");
    struct VendoredMetas {
        base: serde_json::Value,
        dialect: serde_json::Value,
        vocabulary: serde_json::Value,
    }
    impl jsonschema::Retrieve for VendoredMetas {
        fn retrieve(
            &self,
            uri: &jsonschema::Uri<String>,
        ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
            match uri.as_str() {
                "https://spec.openapis.org/oas/3.1/schema/2025-11-23" => Ok(self.base.clone()),
                "https://spec.openapis.org/oas/3.1/dialect/2024-11-10" => Ok(self.dialect.clone()),
                "https://spec.openapis.org/oas/3.1/meta/2024-11-10" => Ok(self.vocabulary.clone()),
                other => Err(format!("no vendored meta-schema for {other}").into()),
            }
        }
    }
    let validator_31 = jsonschema::options()
        .with_retriever(VendoredMetas {
            base: meta_31.clone(),
            dialect: meta_31_dialect,
            vocabulary: meta_31_vocabulary,
        })
        .build(&meta_31_schema_base)
        .expect("3.1 schema-base meta compiles");
    let validator_30 = jsonschema::validator_for(&meta_30).expect("3.0 meta-schema compiles");

    let full_surface = |version: OasVersion| {
        OpenApi::default()
            .oas_version(version)
            .title("Meta-schema conformance")
            .version("1.0.0")
            .description("Exercises the exporter's whole document surface.")
            .contact("Specta", "https://specta.dev")
            .license_spdx("MIT", "MIT")
            .server_described("https://api.example.com", "Production")
            .tag("recipes", "Recipe endpoints")
            .bearer_security_scheme("api_key", "sk_...")
            .operation(
                Operation::get("/recipes/{slug}")
                    .operation_id("getRecipe")
                    .tag("recipes")
                    .summary("Fetch one recipe")
                    .path_param::<String>("slug")
                    .parameter(
                        specta_openapi::Param::query::<u32>("limit")
                            .description("Max results")
                            .example(serde_json::json!(10)),
                    )
                    .header_param::<String>("x-request-id")
                    .response::<Recipe>(200, "The recipe")
                    .response_as::<ApiError>(404, "No such recipe", "application/problem+json")
                    .security([("api_key", Vec::new())])
                    .security_optional(),
            )
            .operation(
                Operation::post("/recipes")
                    .operation_id("createRecipe")
                    .tag("recipes")
                    .request_body::<NewRecipe>()
                    .response::<Recipe>(201, "Created")
                    .empty_response(204, "Nothing to do"),
            )
            .export_document(&recipe_types(), specta_serde::Format)
            .expect("full-surface document exports")
    };

    let (types, _) = crate::types();
    let corpus_31 = OpenApi::default()
        .export_document(&types, specta_serde::Format)
        .expect("3.1 corpus exports");
    let corpus_30 = OpenApi::default()
        .oas_version(OasVersion::V3_0)
        .schema_mode(SchemaMode::Compatible)
        .export_document(&types, specta_serde::Format)
        .expect("3.0 corpus exports");

    // Prove the deep net bites where the base meta is blind by design: a
    // corrupt Schema Object passes the base 3.1 meta (which skips Schema
    // Object validation) and must fail schema-base.
    let base_only = jsonschema::validator_for(&meta_31).expect("3.1 base meta compiles");
    let mut corrupted = full_surface(OasVersion::V3_1);
    corrupted["components"]["schemas"]["Recipe"]["type"] = serde_json::json!(123);
    assert!(
        base_only.iter_errors(&corrupted).next().is_none(),
        "the base meta skips Schema Objects by design; if this fires, drop the schema-base layer"
    );
    assert!(
        validator_31.iter_errors(&corrupted).next().is_some(),
        "schema-base must reject a corrupt Schema Object"
    );

    let cases = [
        (
            "3.1 full-surface",
            full_surface(OasVersion::V3_1),
            &validator_31,
        ),
        (
            "3.0 full-surface",
            full_surface(OasVersion::V3_0),
            &validator_30,
        ),
        ("3.1 corpus", corpus_31, &validator_31),
        ("3.0 corpus", corpus_30, &validator_30),
    ];
    for (label, document, validator) in cases {
        let errors: Vec<String> = validator
            .iter_errors(&document)
            .map(|error| format!("  {} at {}", error, error.instance_path()))
            .take(8)
            .collect();
        assert!(
            errors.is_empty(),
            "{label} document violates its meta-schema:\n{}",
            errors.join("\n")
        );
    }
}

/// Well-known string-shaped types carry their JSON Schema `format`, keyed by
/// the same identity `specta_typescript::semantic` matches on; overrides and
/// plain strings stay bare.
#[test]
fn openapi_emits_string_formats_for_well_known_types() {
    #[derive(Type)]
    #[specta(collect = false)]
    struct Meeting {
        starts_at: chrono::DateTime<chrono::Utc>,
        day: chrono::NaiveDate,
        stamped: jiff::Timestamp,
        civil_day: jiff::civil::Date,
        id: uuid::Uuid,
        link: url::Url,
        agenda: String,
        #[specta(type = String)]
        overridden: chrono::DateTime<chrono::Utc>,
    }

    for version in [OasVersion::V3_0, OasVersion::V3_1] {
        let document = OpenApi::default()
            .oas_version(version)
            .export_document(
                &Types::default().register::<Meeting>(),
                specta_serde::Format,
            )
            .expect("chrono fields should export");
        let properties = &document["components"]["schemas"]["Meeting"]["properties"];
        assert_eq!(properties["starts_at"]["format"], "date-time");
        assert_eq!(properties["day"]["format"], "date");
        assert_eq!(properties["stamped"]["format"], "date-time");
        assert_eq!(properties["civil_day"]["format"], "date");
        assert_eq!(properties["id"]["format"], "uuid");
        assert_eq!(properties["link"]["format"], "uri");
        assert!(properties["agenda"].get("format").is_none());
        assert!(
            properties["overridden"].get("format").is_none(),
            "a type override must win over the format table"
        );
    }
}

/// Built-in types keep the string and number formats they get as component
/// fields when they are used directly as an operation's parameter, body or
/// response: the format belongs to the type, not to where it is written out.
#[derive(Type)]
#[specta(collect = false)]
struct OperationFormats {
    path_id: uuid::Uuid,
    query_id: uuid::Uuid,
    starts_at: chrono::DateTime<chrono::Utc>,
    links: Vec<url::Url>,
    count: i64,
}

#[test]
fn operation_types_keep_the_formats_their_fields_get() {
    let types = Types::default().register::<OperationFormats>();
    let formats: [(&str, Box<dyn Format>); 2] = [
        ("unified", Box::new(specta_serde::Format)),
        ("phased", Box::new(specta_serde::PhasesFormat)),
    ];
    for (name, format) in formats {
        let document = OpenApi::default()
            .operation(
                Operation::post("/formats/{id}")
                    .path_param::<uuid::Uuid>("id")
                    .query_param::<uuid::Uuid>("cursor")
                    .request_body::<chrono::DateTime<chrono::Utc>>()
                    .response::<Vec<url::Url>>(200, "Links")
                    .response::<i64>(201, "Count"),
            )
            .export_document(&types, format)
            .unwrap_or_else(|error| panic!("{name} export failed: {error}"));

        let fields = &document["components"]["schemas"]["OperationFormats"]["properties"];
        let post = &document["paths"]["/formats/{id}"]["post"];
        assert_eq!(
            post["parameters"][0]["schema"], fields["path_id"],
            "{name}: a Uuid path parameter"
        );
        assert_eq!(
            post["parameters"][1]["schema"], fields["query_id"],
            "{name}: a Uuid query parameter"
        );
        assert_eq!(
            post["requestBody"]["content"]["application/json"]["schema"], fields["starts_at"],
            "{name}: a DateTime<Utc> request body"
        );
        assert_eq!(
            post["responses"]["200"]["content"]["application/json"]["schema"], fields["links"],
            "{name}: a Vec<Url> response"
        );
        assert_eq!(
            post["responses"]["201"]["content"]["application/json"]["schema"], fields["count"],
            "{name}: an i64 response"
        );
    }
}

/// A built-in used directly by an operation keeps its format even when the
/// exported collection contains no declaration for it at all: an API whose
/// registered models have no `Uuid` field still documents a `Uuid` path
/// parameter as a UUID.
#[test]
fn top_level_builtins_keep_formats_without_registered_models() {
    let formats: [(&str, Box<dyn Format>); 2] = [
        ("unified", Box::new(specta_serde::Format)),
        ("phased", Box::new(specta_serde::PhasesFormat)),
    ];
    for (name, format) in formats {
        let document = OpenApi::default()
            .operation(
                Operation::post("/builtins/{id}")
                    .path_param::<uuid::Uuid>("id")
                    .request_body::<chrono::DateTime<chrono::Utc>>()
                    .response::<Vec<url::Url>>(200, "Links"),
            )
            .export_document(&Types::default(), format)
            .unwrap_or_else(|error| panic!("{name} export failed: {error}"));

        let post = &document["paths"]["/builtins/{id}"]["post"];
        assert_eq!(
            post["parameters"][0]["schema"],
            serde_json::json!({"type": "string", "format": "uuid"}),
            "{name}: a Uuid path parameter"
        );
        assert_eq!(
            post["requestBody"]["content"]["application/json"]["schema"],
            serde_json::json!({"type": "string", "format": "date-time"}),
            "{name}: a DateTime<Utc> request body"
        );
        assert_eq!(
            post["responses"]["200"]["content"]["application/json"]["schema"],
            serde_json::json!({"type": "array", "items": {"type": "string", "format": "uri"}}),
            "{name}: a Vec<Url> response"
        );
        assert_eq!(
            document["components"],
            serde_json::json!({}),
            "{name}: the built-ins' identity declarations must not become components: {document}"
        );
    }
}

/// A named type an inline operation body refers to is a component the user
/// must have registered; resolving the body against the operation's own
/// collection must not conjure one.
#[derive(Type)]
#[specta(collect = false)]
struct UnregisteredNamedField {
    #[allow(dead_code)]
    value: u32,
}

#[derive(Type)]
#[specta(collect = false, inline)]
struct InlineWithNamedField {
    nested: UnregisteredNamedField,
}

#[test]
fn an_inline_body_with_an_unregistered_named_field_still_fails() {
    // The same operation also uses a built-in, whose captured declaration is
    // importable; that must not hide the dangling reference.
    let error = OpenApi::default()
        .operation(
            Operation::post("/nested/{id}")
                .path_param::<uuid::Uuid>("id")
                .response::<InlineWithNamedField>(200, "nested"),
        )
        .export_document(&Types::default(), specta_serde::Format)
        .expect_err("a named field the user did not register must not resolve");

    assert!(
        matches!(&error, specta_openapi::Error::JsonSchema(_)),
        "expected the exporter's dangling reference, got {error}"
    );
    assert!(
        error.to_string().contains("dangling named reference"),
        "{error}"
    );
    assert!(
        error.to_string().contains("UnregisteredNamedField"),
        "{error}"
    );
}

#[test]
fn an_operation_type_outside_the_collection_is_rejected() {
    let error = OpenApi::default()
        .operation(Operation::get("/recipe").response::<Recipe>(200, "ok"))
        .export_document(&Types::default(), specta_serde::Format)
        .expect_err("an unexported component must not resolve");

    assert!(
        matches!(
            &error,
            specta_openapi::Error::UnregisteredOperationType { type_name }
                if type_name.contains("Recipe")
        ),
        "{error}"
    );
}

#[test]
fn an_inline_body_with_a_registered_named_field_still_inlines() {
    let document = OpenApi::default()
        .operation(Operation::get("/nested").response::<InlineWithNamedField>(200, "nested"))
        .export_document(
            &Types::default().register::<UnregisteredNamedField>(),
            specta_serde::Format,
        )
        .expect("a registered field should resolve");

    assert_eq!(component_names(&document), ["UnregisteredNamedField"]);
    let schema = &document["paths"]["/nested"]["get"]["responses"]["200"]["content"]["application/json"]
        ["schema"];
    assert!(
        schema.get("$ref").is_none(),
        "the inline body stays in place: {schema}"
    );
    assert_eq!(
        schema["properties"]["nested"]["$ref"],
        "#/components/schemas/UnregisteredNamedField"
    );
}

/// Resolving an operation's built-ins must not change the components the user's
/// own collection exports: no built-in becomes a component, and no existing
/// component is renamed or added.
#[test]
fn operation_builtins_do_not_add_components() {
    let types = recipe_types();
    let formats: [(&str, fn() -> Box<dyn Format>); 2] = [
        ("unified", || Box::new(specta_serde::Format)),
        ("phased", || Box::new(specta_serde::PhasesFormat)),
    ];
    for (name, format) in formats {
        let with_operations = OpenApi::default()
            .operation(
                Operation::post("/format/{id}")
                    .path_param::<uuid::Uuid>("id")
                    .request_body::<chrono::DateTime<chrono::Utc>>()
                    .response::<Recipe>(200, "The recipe")
                    .response::<Vec<url::Url>>(201, "Links"),
            )
            .export_document(&types, format())
            .unwrap_or_else(|error| panic!("{name} export failed: {error}"));
        let without_operations = OpenApi::default()
            .export_document(&types, format())
            .unwrap_or_else(|error| panic!("{name} export failed: {error}"));

        assert_eq!(
            with_operations["components"], without_operations["components"],
            "{name}: describing built-in operation types changed the exported components"
        );
        assert_eq!(
            component_names(&with_operations),
            ["ApiError", "NewRecipe", "Recipe"],
            "{name}"
        );
        assert_eq!(
            with_operations["paths"]["/format/{id}"]["post"]["parameters"][0]["schema"]["format"],
            "uuid",
            "{name}"
        );
    }
}

/// A user component named like a built-in. Its component key must not move
/// when an operation also uses the built-in directly.
mod mine {
    use specta::Type;

    #[derive(Type)]
    #[specta(collect = false)]
    pub struct Uuid {
        pub value: u32,
    }
}

#[test]
fn a_user_component_sharing_a_builtins_name_keeps_its_key() {
    let types = Types::default().register::<mine::Uuid>();
    let formats: [(&str, fn() -> Box<dyn Format>); 2] = [
        ("unified", || Box::new(specta_serde::Format)),
        ("phased", || Box::new(specta_serde::PhasesFormat)),
    ];
    for (name, format) in formats {
        let document = OpenApi::default()
            .operation(
                Operation::get("/by-id/{id}")
                    .path_param::<uuid::Uuid>("id")
                    .response::<mine::Uuid>(200, "The user's type"),
            )
            .export_document(&types, format())
            .unwrap_or_else(|error| panic!("{name} export failed: {error}"));
        let without_operations = OpenApi::default()
            .export_document(&types, format())
            .unwrap_or_else(|error| panic!("{name} export failed: {error}"));

        let get = &document["paths"]["/by-id/{id}"]["get"];
        assert_eq!(
            get["parameters"][0]["schema"],
            serde_json::json!({"type": "string", "format": "uuid"}),
            "{name}: a uuid::Uuid path parameter"
        );
        assert_eq!(
            get["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/Uuid",
            "{name}: the user's component keeps its key"
        );
        assert_eq!(
            component_names(&document),
            ["Uuid"],
            "{name}: the built-in must not add a component"
        );
        assert_eq!(
            document["components"], without_operations["components"],
            "{name}: the user's component is unchanged"
        );
    }
}

/// Operations resolve per phase: request bodies and parameters describe what
/// the server deserializes, responses what it serializes. Under the unified
/// format both sides are one component; under `PhasesFormat` a type whose
/// phases diverge splits, and each side references its own projection.
#[test]
fn operations_are_phase_aware_under_phases_format() {
    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false)]
    struct Draft {
        id: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    }

    let operation = || {
        Operation::post("/drafts")
            .request_body::<Draft>()
            .response::<Draft>(201, "Created")
    };

    let unified = OpenApi::default()
        .operation(operation())
        .export_document(&Types::default().register::<Draft>(), specta_serde::Format)
        .expect("unified export");
    let op = &unified["paths"]["/drafts"]["post"];
    assert_eq!(
        op["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Draft"
    );
    assert_eq!(
        op["responses"]["201"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Draft"
    );

    let phased = OpenApi::default()
        .operation(operation())
        .export_document(
            &Types::default().register::<Draft>(),
            specta_serde::PhasesFormat,
        )
        .expect("phased export");
    let op = &phased["paths"]["/drafts"]["post"];
    assert_eq!(
        op["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Draft_Deserialize"
    );
    assert_eq!(
        op["responses"]["201"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Draft_Serialize"
    );

    // The projections say different, individually true things about `note`:
    // serialization omits it when `None` and never writes null; a client may
    // send it absent, null, or a string.
    let serialize = &phased["components"]["schemas"]["Draft_Serialize"];
    let deserialize = &phased["components"]["schemas"]["Draft_Deserialize"];
    assert_eq!(serialize["required"], serde_json::json!(["id"]));
    assert_eq!(deserialize["required"], serde_json::json!(["id"]));
    assert_eq!(serialize["properties"]["note"]["type"], "string");
    assert!(
        deserialize["properties"]["note"].get("anyOf").is_some()
            || deserialize["properties"]["note"]["type"].is_array(),
        "the deserialize projection should admit null: {}",
        deserialize["properties"]["note"]
    );
}

/// A plain `Option` field - no serde attributes at all - also splits per
/// phase: serde always writes the key on the way out and accepts its absence
/// on the way in, so the serialize projection lists it required-and-nullable
/// while the deserialize projection drops it from `required`. Both statements
/// are exactly true for their direction; a single-schema generator must pick
/// one and be half-wrong.
#[test]
fn plain_option_fields_split_per_phase() {
    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false)]
    struct Plain {
        plain: Option<String>,
        id: u32,
    }

    let phased = OpenApi::default()
        .operation(
            Operation::post("/p")
                .request_body::<Plain>()
                .response::<Plain>(201, "Created"),
        )
        .export_document(
            &Types::default().register::<Plain>(),
            specta_serde::PhasesFormat,
        )
        .expect("phased export");

    let op = &phased["paths"]["/p"]["post"];
    assert_eq!(
        op["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Plain_Deserialize"
    );
    assert_eq!(
        op["responses"]["201"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/Plain_Serialize"
    );
    let schemas = &phased["components"]["schemas"];
    assert_eq!(
        schemas["Plain_Serialize"]["required"],
        serde_json::json!(["plain", "id"])
    );
    assert_eq!(
        schemas["Plain_Deserialize"]["required"],
        serde_json::json!(["id"])
    );
}

#[derive(Type)]
#[allow(non_camel_case_types)]
#[specta(collect = false)]
struct __specta_openapi_probe {
    value: String,
}

#[test]
fn a_user_type_can_use_the_probe_preferred_name() {
    let types = Types::default().register::<__specta_openapi_probe>();
    let document = OpenApi::default()
        .operation(
            Operation::get("/probe").response::<__specta_openapi_probe>(200, "The user's type"),
        )
        .export_document(&types, specta_serde::Format)
        .expect("the internal probe must not reserve a user-visible name");

    assert_eq!(
        document["paths"]["/probe"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]
            ["$ref"],
        "#/components/schemas/__specta_openapi_probe"
    );
    assert!(
        document["components"]["schemas"]
            .get("__specta_openapi_probe")
            .is_some()
    );
}

/// A status may carry several media types. Two declarations for the same
/// status and media type are a mistake, not a silent overwrite.
#[test]
fn responses_with_the_same_status_merge_content_types() {
    let document = OpenApi::default()
        .operation(
            Operation::get("/merged")
                .response::<bool>(200, "Success")
                .response_as::<String>(200, "Success", "text/plain"),
        )
        .export_document(&Types::default(), NoSerdeAttrs)
        .expect("distinct content types merge");

    let content = &document["paths"]["/merged"]["get"]["responses"]["200"]["content"];
    assert!(
        content["application/json"]["schema"].is_object(),
        "{content}"
    );
    assert!(content["text/plain"]["schema"].is_object(), "{content}");
}

#[test]
fn duplicate_responses_are_rejected() {
    let error = OpenApi::default()
        .operation(
            Operation::get("/duplicate")
                .response::<bool>(200, "Success")
                .response::<u32>(200, "Success"),
        )
        .export_document(&Types::default(), NoSerdeAttrs)
        .expect_err("a duplicate status and media type must not be overwritten");

    assert!(matches!(
        error,
        specta_openapi::Error::DuplicateResponse { status: 200, .. }
    ));
}

/// OpenAPI gives each status one description, so a second, different one must
/// not be dropped silently.
/// https://github.com/specta-rs/specta/pull/645#discussion_r4711252533
#[test]
fn conflicting_response_descriptions_are_rejected() {
    let error = OpenApi::default()
        .operation(
            Operation::get("/conflict")
                .response::<bool>(200, "First")
                .response_as::<String>(200, "Second", "text/plain"),
        )
        .export_document(&Types::default(), NoSerdeAttrs)
        .expect_err("a second description for one status must not be dropped");

    assert!(matches!(
        error,
        specta_openapi::Error::ConflictingResponseDescription { status: 200, ref first, ref second, .. }
            if first == "First" && second == "Second"
    ));
}

/// An inline operation body - one the exporter writes in place rather than as
/// a component - still goes through the caller's format: `rename_all` renames
/// its keys and a unified `Option` field is no longer required.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, inline)]
#[serde(rename_all = "camelCase")]
struct InlineRenamedBody {
    some_field: u8,
    maybe: Option<u8>,
}

#[test]
fn inline_operation_bodies_are_formatted_like_components() {
    let document = OpenApi::default()
        .operation(
            Operation::post("/inline")
                .request_body::<InlineRenamedBody>()
                .response::<InlineRenamedBody>(200, "Created"),
        )
        .export_document(
            &Types::default().register::<InlineRenamedBody>(),
            specta_serde::Format,
        )
        .expect("an inline body should be formatted");

    let post = &document["paths"]["/inline"]["post"];
    for schema in [
        &post["requestBody"]["content"]["application/json"]["schema"],
        &post["responses"]["200"]["content"]["application/json"]["schema"],
    ] {
        assert!(
            schema["properties"].get("someField").is_some(),
            "the renamed key must be used: {schema}"
        );
        assert!(
            schema["properties"].get("some_field").is_none(),
            "the Rust key must not appear: {schema}"
        );
        assert_eq!(
            schema["required"],
            serde_json::json!(["someField"]),
            "a unified Option field is not required: {schema}"
        );
    }

    assert!(
        document["components"]
            .get("schemas")
            .is_none_or(|schemas| schemas.as_object().is_none_or(serde_json::Map::is_empty)),
        "the inline body and the probe must leave no components behind: {document}"
    );
}

/// The same inline body with a per-phase field rename: the request documents
/// the deserialize key and the response the serialize key.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, inline)]
struct InlinePhaseBody {
    #[serde(rename(serialize = "serField", deserialize = "deField"))]
    some_field: u8,
}

#[test]
fn inline_operation_bodies_resolve_per_phase() {
    let document = OpenApi::default()
        .operation(
            Operation::post("/phase")
                .request_body::<InlinePhaseBody>()
                .response::<InlinePhaseBody>(200, "Created"),
        )
        .export_document(
            &Types::default().register::<InlinePhaseBody>(),
            specta_serde::PhasesFormat,
        )
        .expect("an inline body should split per phase");

    let post = &document["paths"]["/phase"]["post"];
    let request = &post["requestBody"]["content"]["application/json"]["schema"];
    let response = &post["responses"]["200"]["content"]["application/json"]["schema"];

    assert_eq!(
        request["required"],
        serde_json::json!(["deField"]),
        "{request}"
    );
    assert_eq!(
        response["required"],
        serde_json::json!(["serField"]),
        "{response}"
    );
    assert!(
        document["components"]
            .get("schemas")
            .is_none_or(|schemas| schemas.as_object().is_none_or(serde_json::Map::is_empty)),
        "the inline body and the probe must leave no components behind: {document}"
    );
}

/// A real component named by the same rename an inline body carries.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
struct NamedBody {
    #[allow(dead_code)]
    value: u32,
}

/// An inline body whose container rename matches a real component. The rename
/// means nothing for a body with no name of its own, and must not rename the
/// temporary declaration the resolver formats.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, inline)]
#[serde(rename = "NamedBody")]
struct InlineRenamedClash {
    #[allow(dead_code)]
    other: u32,
}

fn component_names(document: &serde_json::Value) -> Vec<&str> {
    document["components"]["schemas"]
        .as_object()
        .map(|schemas| schemas.keys().map(String::as_str).collect())
        .unwrap_or_default()
}

fn assert_only_named_body_components(document: &serde_json::Value) {
    assert_eq!(
        component_names(document),
        ["NamedBody"],
        "the temporary declaration must not leak or rename the user's: {document}"
    );
    let request = &document["paths"]["/clash"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(
        request.get("$ref").is_none(),
        "an inline body stays in place: {request}"
    );
    assert_eq!(
        request["properties"]["other"]["type"], "integer",
        "{request}"
    );
}

#[test]
fn an_inline_body_container_rename_does_not_reach_its_temporary_declaration() {
    let types = Types::default()
        .register::<NamedBody>()
        .register::<InlineRenamedClash>();
    for (name, format) in [
        ("unified", Box::new(specta_serde::Format) as Box<dyn Format>),
        (
            "phased",
            Box::new(specta_serde::PhasesFormat) as Box<dyn Format>,
        ),
    ] {
        let document = OpenApi::default()
            .operation(
                Operation::post("/clash")
                    .request_body::<InlineRenamedClash>()
                    .response::<NamedBody>(200, "Created"),
            )
            .export_document(&types, format)
            .unwrap_or_else(|err| panic!("{name} export failed: {err}"));
        assert_only_named_body_components(&document);
        assert_eq!(
            document["paths"]["/clash"]["post"]["responses"]["200"]["content"]["application/json"]
                ["schema"]["$ref"],
            "#/components/schemas/NamedBody"
        );
    }
}

/// A user type whose name ends in a phase suffix must not be clashed with the
/// halves a temporary declaration's split generates.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[allow(non_camel_case_types)]
struct __specta_openapi_probe_type_Serialize {
    #[allow(dead_code)]
    value: u32,
}

#[test]
fn a_users_phase_suffixed_name_does_not_collide_with_a_temporary() {
    let document = OpenApi::default()
        .operation(
            Operation::post("/halves")
                .request_body::<InlinePhaseBody>()
                .response::<__specta_openapi_probe_type_Serialize>(200, "Created"),
        )
        .export_document(
            &Types::default()
                .register::<__specta_openapi_probe_type_Serialize>()
                .register::<InlinePhaseBody>(),
            specta_serde::PhasesFormat,
        )
        .expect("export should succeed");

    assert_eq!(
        component_names(&document),
        ["__specta_openapi_probe_type_Serialize"],
        "the generated declaration names must avoid a user's phase name: {document}"
    );
    assert_eq!(
        document["paths"]["/halves"]["post"]["responses"]["200"]["content"]["application/json"]["schema"]
            ["$ref"],
        "#/components/schemas/__specta_openapi_probe_type_Serialize"
    );
}

/// An inline body whose field type the formatter below rejects.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, inline)]
struct InlineRejectedBody {
    #[allow(dead_code)]
    field: u8,
}

struct RejectU8;

impl Format for RejectU8 {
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
        match dt {
            DataType::Primitive(Primitive::u8) => Err("u8 is rejected".into()),
            dt => Ok(std::borrow::Cow::Borrowed(dt)),
        }
    }
}

#[test]
fn a_formatter_error_in_an_inline_body_names_the_real_type() {
    let err = OpenApi::default()
        .operation(Operation::post("/reject").request_body::<InlineRejectedBody>())
        .export_document(&Types::default(), RejectU8)
        .expect_err("the formatter rejects u8")
        .to_string();

    assert_eq!(
        err,
        "format error: while formatting test::openapi::InlineRejectedBody.field: u8 is rejected"
    );
    assert!(
        !err.contains("__specta_openapi_probe"),
        "the internal declaration must not be named: {err}"
    );
}

/// A generic inline body: its temporary declaration is named for the outer type,
/// without the arguments that would make the name unreadable (and can contain
/// `::` themselves).
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, inline)]
struct GenericWrapper<T> {
    #[allow(dead_code)]
    fixed: u8,
    #[allow(dead_code)]
    value: T,
}

#[test]
fn a_generic_inline_body_is_named_without_its_arguments() {
    let err = OpenApi::default()
        .operation(Operation::post("/wrapper").request_body::<GenericWrapper<u8>>())
        .export_document(&Types::default(), RejectU8)
        .expect_err("the formatter rejects u8")
        .to_string();

    assert_eq!(
        err,
        "format error: while formatting test::openapi::GenericWrapper.fixed: u8 is rejected"
    );
}

/// A component and an inline body whose Rust type names are both `Body`.
mod named_component {
    use serde::{Deserialize, Serialize};
    use specta::Type;

    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false)]
    pub struct Body {
        #[allow(dead_code)]
        pub value: u64,
    }
}

mod inline_body {
    use serde::{Deserialize, Serialize};
    use specta::Type;

    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false, inline)]
    pub struct Body {
        #[allow(dead_code)]
        pub other: u32,
    }
}

struct RejectU32;

impl Format for RejectU32 {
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
        match dt {
            DataType::Primitive(Primitive::u32) => Err("u32 is rejected".into()),
            dt => Ok(std::borrow::Cow::Borrowed(dt)),
        }
    }
}

#[test]
fn an_inline_body_named_like_a_component_takes_a_suffix() {
    let types = Types::default().register::<named_component::Body>();

    let document = OpenApi::default()
        .operation(
            Operation::post("/suffix")
                .request_body::<inline_body::Body>()
                .response::<named_component::Body>(200, "Created"),
        )
        .export_document(&types, specta_serde::Format)
        .expect("export should succeed");

    assert_eq!(
        component_names(&document),
        ["Body"],
        "the temporary must be removed, leaving the user's component: {document}"
    );
    let request = &document["paths"]["/suffix"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(
        request.get("$ref").is_none(),
        "the inline body stays in place: {request}"
    );
    assert_eq!(
        request["properties"]["other"]["type"], "integer",
        "{request}"
    );

    // The temporary is named after the body's Rust type, and the clash with the
    // component appends a suffix, which the error surfaces.
    let err = OpenApi::default()
        .operation(Operation::post("/suffix").request_body::<inline_body::Body>())
        .export_document(&types, RejectU32)
        .expect_err("the formatter rejects u32")
        .to_string();
    assert!(
        err.contains("test::openapi::inline_body::Body_1.other"),
        "the temporary must take a suffixed copy of the body's name: {err}"
    );
    assert!(
        !err.contains("__specta_openapi_probe"),
        "the internal declaration must not be named: {err}"
    );
}

/// A container rename that only collides after sanitisation. `component_name`
/// turns "my-type" into "my_type", which is also the temporary declaration's
/// name, so the temporary must take a suffix and leave the user's component
/// unchanged.
#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false)]
#[serde(rename = "my-type")]
struct HyphenRename {
    #[allow(dead_code)]
    value: u64,
}

#[derive(Type, Serialize, Deserialize)]
#[specta(collect = false, inline)]
#[allow(non_camel_case_types)]
struct my_type {
    #[allow(dead_code)]
    other: u32,
}

#[test]
fn a_rename_that_collides_after_sanitising_takes_a_suffix() {
    let types = Types::default().register::<HyphenRename>();
    for (name, format) in [
        ("unified", Box::new(specta_serde::Format) as Box<dyn Format>),
        (
            "phased",
            Box::new(specta_serde::PhasesFormat) as Box<dyn Format>,
        ),
    ] {
        let document = OpenApi::default()
            .operation(
                Operation::post("/sanitised")
                    .request_body::<my_type>()
                    .response::<HyphenRename>(200, "Created"),
            )
            .export_document(&types, format)
            .unwrap_or_else(|err| panic!("{name} export failed: {err}"));

        assert_eq!(
            component_names(&document),
            ["my_type"],
            "the user's sanitised component must survive alone: {document}"
        );
        let request = &document["paths"]["/sanitised"]["post"]["requestBody"]["content"]["application/json"]
            ["schema"];
        assert!(
            request.get("$ref").is_none(),
            "the inline body stays in place: {request}"
        );
        assert_eq!(
            request["properties"]["other"]["type"], "integer",
            "{request}"
        );
        assert_eq!(
            document["paths"]["/sanitised"]["post"]["responses"]["200"]["content"]["application/json"]
                ["schema"]["$ref"],
            "#/components/schemas/my_type"
        );
    }
}

/// A custom format that projects `RenamedByFormat` onto the name `Bar`, as
/// a format mapping a Rust type onto its wire name would.
struct RenameToBar;

impl Format for RenameToBar {
    fn map_types<'a>(
        &'a self,
        types: &'a Types,
    ) -> Result<std::borrow::Cow<'a, Types>, specta::FormatError> {
        let mut types = types.clone();
        types.for_each_named_mut(|ndt| {
            if ndt.name == "RenamedByFormat" {
                ndt.name = "Bar".into();
            }
        });
        Ok(std::borrow::Cow::Owned(types))
    }

    fn map_type<'a>(
        &'a self,
        _: &'a Types,
        dt: &'a DataType,
    ) -> Result<std::borrow::Cow<'a, DataType>, specta::FormatError> {
        Ok(std::borrow::Cow::Borrowed(dt))
    }
}

#[derive(Type)]
#[specta(collect = false)]
struct RenamedByFormat {
    #[allow(dead_code)]
    value: u64,
}

/// An inline body whose Rust type is named what the format above renames a
/// declaration to. Its module differs so the exporter would qualify both, not
/// reject them as one key.
mod inline_renamed {
    use serde::{Deserialize, Serialize};
    use specta::Type;

    #[derive(Type, Serialize, Deserialize)]
    #[specta(collect = false, inline)]
    pub struct Bar {
        #[allow(dead_code)]
        pub other: u32,
    }
}

fn assert_renamed_component_survives(document: &serde_json::Value) {
    assert_eq!(
        component_names(document),
        ["Bar"],
        "the temporary must not take the renamed component's name: {document}"
    );
    assert_eq!(
        document["paths"]["/renamed"]["post"]["responses"]["200"]["content"]["application/json"]["schema"]
            ["$ref"],
        "#/components/schemas/Bar",
        "the user's component must keep its unqualified key: {document}"
    );
    let request = &document["paths"]["/renamed"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(
        request.get("$ref").is_none(),
        "the inline body stays in place: {request}"
    );
    assert_eq!(
        request["properties"]["other"]["type"], "integer",
        "{request}"
    );
}

/// A format's `map_types` rename is what the components are keyed by, so a
/// temporary declaration must avoid the renamed name, not the Rust one.
#[test]
fn a_format_rename_is_reserved_from_a_temporary_declaration() {
    let document = OpenApi::default()
        .operation(
            Operation::post("/renamed")
                .request_body::<inline_renamed::Bar>()
                .response::<RenamedByFormat>(200, "Created"),
        )
        .export_document(&Types::default().register::<RenamedByFormat>(), RenameToBar)
        .expect("export should succeed");

    assert_renamed_component_survives(&document);
}

/// The same rename on a declaration with no module path: it keeps the
/// unqualified key, so a temporary that took the renamed name would make the
/// cleanup delete the user's component as if it were the temporary.
#[test]
fn an_unqualified_renamed_component_is_not_deleted_as_a_temporary() {
    let mut types = Types::default().register::<RenamedByFormat>();
    types.for_each_named_mut(|ndt| ndt.module_path = String::new().into());

    let document = OpenApi::default()
        .operation(
            Operation::post("/renamed")
                .request_body::<inline_renamed::Bar>()
                .response::<RenamedByFormat>(200, "Created"),
        )
        .export_document(&types, RenameToBar)
        .expect("export should succeed");

    assert_renamed_component_survives(&document);
}

/// A chain of `len` declarations, each referring to the next with a plain
/// `$ref`.
fn reference_chain(len: usize) -> Types {
    use specta::datatype::{Field, NamedDataType, Primitive, Struct};

    let mut types = Types::default();
    let declarations = (0..len)
        .map(|index| types.declare(NamedDataType::new(format!("Chain{index:04}"))))
        .collect::<Vec<_>>();
    for (index, declaration) in declarations.iter().enumerate() {
        let body = match declarations.get(index + 1) {
            Some(next) => Struct::named()
                .field("next", Field::new(next.reference(vec![]).into()))
                .build(),
            None => Struct::named()
                .field("value", Field::new(Primitive::u32.into()))
                .build(),
        };
        types
            .get_mut(declaration)
            .expect("the declaration was just made")
            .ty = Some(body);
    }
    types
}

/// OpenAPI renders the same definitions through the JSON Schema exporter, so a
/// long reference chain must not overflow there either.
#[test]
fn openapi_renders_a_long_reference_chain_without_overflowing() {
    const LEN: usize = 3_000;
    let types = reference_chain(LEN);
    let document = OpenApi::default()
        .export_document(&types, NoSerdeAttrs)
        .expect("a long reference chain exports");
    let schemas = document["components"]["schemas"]
        .as_object()
        .expect("schemas");
    assert_eq!(schemas.len(), LEN);
    assert_eq!(
        schemas["Chain0000"]["properties"]["next"]["$ref"],
        "#/components/schemas/Chain0001"
    );
    assert_eq!(
        schemas["Chain2999"]["properties"]["value"]["type"],
        "integer"
    );
}
