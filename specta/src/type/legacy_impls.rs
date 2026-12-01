use crate::{Type, Types};
#[allow(unused_imports)]
use crate::{datatype::*, r#type::impls::*, r#type::macros::impl_ndt};

// Several majors of a crate can be supported at once. Each major's block aliases
// its dependency to the canonical crate name (`use bson2 as bson;`) so the
// generated name and module path stay `bson` for exporters' semantic rules and
// for the exported namespace. Identity is no longer derived from that path:
// `impl_ndt!` declares a marker per expansion, and a block that shares a wire
// shape with another major uses `@identity_version N` to opt into one keyed
// declaration whose version is the major.

// `String` requires `std` feature, while `str` does not.
// We can't use `str` in a lot of places because it's not `Sized`, so this bridges that.
#[allow(unused)]
pub struct String;
impl Type for String {
    fn definition(types: &mut Types) -> DataType {
        str::definition(types)
    }
}

#[cfg(feature = "indexmap1")]
#[cfg_attr(docsrs, doc(cfg(feature = "indexmap1")))]
const _: () = {
    use indexmap1 as indexmap;
    impl_ndt!(
        indexmap::IndexSet<T> as PrimitiveSet<T> = passthrough;
        indexmap::IndexMap<K, V> as PrimitiveMap<K, V> = passthrough;
    );
};

#[cfg(feature = "indexmap2")]
#[cfg_attr(docsrs, doc(cfg(feature = "indexmap2")))]
const _: () = {
    impl_ndt!(
        indexmap::IndexSet<T> as PrimitiveSet<T> = passthrough;
        indexmap::IndexMap<K, V> as PrimitiveMap<K, V> = passthrough;
    );
};

#[cfg(feature = "ordered-float")]
#[cfg_attr(docsrs, doc(cfg(feature = "ordered-float")))]
impl_ndt!(
    ordered_float::OrderedFloat<T> where { T: Type + ordered_float::FloatCore } as T = inline;
    ordered_float::NotNan<T> where { T: Type + ordered_float::FloatCore } as T = inline;
);

#[cfg(feature = "heapless")]
#[cfg_attr(docsrs, doc(cfg(feature = "heapless")))]
const _: () = {
    impl_ndt!(
        // Sequential containers
        heapless::Vec<T> <T, const N: usize, LenT> where { T: Type, LenT: heapless::LenType } as [T] = passthrough;
        heapless::Deque<T> <T, const N: usize> where { T: Type } as [T] = passthrough;
        heapless::HistoryBuf<T> <T, const N: usize> where { T: Type } as [T] = passthrough;
        heapless::BinaryHeap<T> <T, K, const N: usize> where { T: Type + Ord, K: heapless::binary_heap::Kind } as [T] = passthrough;

        // Sets
        heapless::IndexSet<T> <T, S, const N: usize> where { T: Type + Eq + core::hash::Hash, S: core::hash::BuildHasher } as PrimitiveSet<T> = passthrough;

        // Maps
        heapless::IndexMap<K, V> <K, V, S, const N: usize> where { K: Type + Eq + core::hash::Hash, V: Type, S: core::hash::BuildHasher } as PrimitiveMap<K, V> = passthrough;
        heapless::LinearMap<K, V> <K, V, const N: usize> where { K: Type + Eq, V: Type } as PrimitiveMap<K, V> = passthrough;

        // String container
        heapless::String <const N: usize, LenT> where { LenT: heapless::LenType } as str = inline;
    );
};

#[cfg(feature = "semver1")]
#[cfg_attr(docsrs, doc(cfg(feature = "semver1")))]
impl_ndt!(
     semver::Version as str = inline;
     semver::VersionReq  as str = inline;
     semver::Comparator  as str = inline;
);

#[cfg(feature = "smol_str03")]
#[cfg_attr(docsrs, doc(cfg(feature = "smol_str03")))]
impl_ndt!(smol_str::SmolStr as str = inline);

#[cfg(feature = "arrayvec")]
#[cfg_attr(docsrs, doc(cfg(feature = "arrayvec")))]
impl_ndt!(
    arrayvec::ArrayString <const N: usize> as str = inline;
    arrayvec::ArrayVec<T> <T, const N: usize> as [T] = passthrough;
);

#[cfg(feature = "smallvec1")]
#[cfg_attr(docsrs, doc(cfg(feature = "smallvec1")))]
impl<T> Type for smallvec::SmallVec<T>
where
    T: smallvec::Array,
    T::Item: Type,
{
    fn definition(types: &mut Types) -> DataType {
        types.define::<[T::Item]>()
    }
}

#[cfg(feature = "bytes1")]
#[cfg_attr(docsrs, doc(cfg(feature = "bytes1")))]
impl_ndt!(
    bytes::Bytes as [u8] = inline;
    bytes::BytesMut as [u8] = inline;
);

#[cfg(feature = "bit-vec010")]
#[cfg_attr(docsrs, doc(cfg(feature = "bit-vec010")))]
const _: () = {
    // `bit_vec::BitVec` derives `Serialize` from its private layout, so the wire
    // shape is `{ storage: [B], nbits: usize }`, not a sequence of booleans.
    // The `BitBlock` bound is stricter than the derived `B: Serialize` bound, but
    // every `BitBlock` is one of the primitive integer types Serde supports, so the
    // two are equivalent in practice.
    // https://github.com/specta-rs/specta/issues/597
    impl<B: bit_vec::BitBlock + Type> Type for bit_vec::BitVec<B> {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field("storage", Field::new(<[B]>::definition(types)))
                .field("nbits", Field::new(usize::definition(types)))
                .build()
        }
    }
};

#[cfg(feature = "serde_json1")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde_json1")))]
const _: () = {
    use serde_json::{Map, Number, Value};

    impl_ndt!(
        serde_json::Map<K, V> as PrimitiveMap<K, V> = passthrough;
        serde_json::Value as SerdeValue = named;
        serde_json::Number as SerdeNumber = inline;
    );

    struct SerdeValue;
    impl Type for SerdeValue {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);

            DataType::Enum(Enum {
                variants: vec![
                    ("Null".into(), Variant::unit()),
                    (
                        "Bool".into(),
                        Variant::unnamed()
                            .field(Field::new(bool::definition(types)))
                            .build(),
                    ),
                    (
                        "Number".into(),
                        Variant::unnamed()
                            .field(Field::new(Number::definition(types)))
                            .build(),
                    ),
                    (
                        "String".into(),
                        Variant::unnamed()
                            .field(Field::new(str::definition(types)))
                            .build(),
                    ),
                    (
                        "Array".into(),
                        Variant::unnamed()
                            .field(Field::new(Vec::<Value>::definition(types)))
                            .build(),
                    ),
                    (
                        "Object".into(),
                        Variant::unnamed()
                            .field(Field::new(Map::<String, Value>::definition(types)))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }

    struct SerdeNumber;
    impl Type for SerdeNumber {
        /// `serde_json::Number` is finite and serializes as an untagged JSON number. Its
        /// `i64`/`u64` variants remain visible so exporters can enforce precision guards
        /// before the finite-number marker collapses the rendered shape without inheriting
        /// the nullability of arbitrary `f64` values.
        fn definition(_: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);
            attributes.insert("specta:finite_number", true);

            DataType::Enum(Enum {
                variants: vec![
                    (
                        "f64".into(),
                        Variant::unnamed()
                            .field(Field::new(DataType::Primitive(Primitive::f64)))
                            .build(),
                    ),
                    (
                        "i64".into(),
                        Variant::unnamed()
                            .field(Field::new(DataType::Primitive(Primitive::i64)))
                            .build(),
                    ),
                    (
                        "u64".into(),
                        Variant::unnamed()
                            .field(Field::new(DataType::Primitive(Primitive::u64)))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }
};

#[cfg(feature = "serde_yaml09")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde_yaml09")))]
const _: () = {
    use serde_yaml::{Mapping, Number, Value, value::TaggedValue};

    impl_ndt!(
        serde_yaml::Mapping as PrimitiveMap<Value, Value> = passthrough;
        serde_yaml::Value as SerdeYamlValue = inline;
        serde_yaml::Number as SerdeYamlNumber = inline;
        // Serde serializes a tagged value as a single-entry map whose key is the
        // tag string, e.g. `{"!Thing": true}`. Specta cannot express the dynamic
        // one-entry key, so a string-keyed map is the closest static shape.
        // Native YAML still renders `!Thing true`.
        // https://github.com/specta-rs/specta/issues/597
        serde_yaml::value::TaggedValue as PrimitiveMap<String, Value> = inline;
    );

    struct SerdeYamlValue;
    impl Type for SerdeYamlValue {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);

            DataType::Enum(Enum {
                variants: vec![
                    ("Null".into(), Variant::unit()),
                    (
                        "Bool".into(),
                        Variant::unnamed()
                            .field(Field::new(bool::definition(types)))
                            .build(),
                    ),
                    (
                        "Number".into(),
                        Variant::unnamed()
                            .field(Field::new(Number::definition(types)))
                            .build(),
                    ),
                    (
                        "String".into(),
                        Variant::unnamed()
                            .field(Field::new(str::definition(types)))
                            .build(),
                    ),
                    (
                        "Sequence".into(),
                        Variant::unnamed()
                            .field(Field::new(Vec::<Value>::definition(types)))
                            .build(),
                    ),
                    (
                        "Mapping".into(),
                        Variant::unnamed()
                            .field(Field::new(Mapping::definition(types)))
                            .build(),
                    ),
                    (
                        "Tagged".into(),
                        Variant::unnamed()
                            .field(Field::new(Box::<TaggedValue>::definition(types)))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }

    struct SerdeYamlNumber;
    impl Type for SerdeYamlNumber {
        fn definition(_: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);

            DataType::Enum(Enum {
                variants: vec![
                    (
                        "f64".into(),
                        Variant::unnamed()
                            .field(Field::new(DataType::Primitive(Primitive::f64)))
                            .build(),
                    ),
                    (
                        "i64".into(),
                        Variant::unnamed()
                            .field(Field::new(DataType::Primitive(Primitive::i64)))
                            .build(),
                    ),
                    (
                        "u64".into(),
                        Variant::unnamed()
                            .field(Field::new(DataType::Primitive(Primitive::u64)))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }
};
#[cfg(feature = "toml1")]
#[cfg_attr(docsrs, doc(cfg(feature = "toml1")))]
const _: () = {
    use toml::{Value, value};

    impl_ndt!(
        toml::map::Map<K, V> as PrimitiveMap<K, V> = passthrough;
        toml::value::Datetime as TomlDatetime = inline;
        toml::Value as TomlValue = inline;
    );

    struct TomlDatetime;
    impl Type for TomlDatetime {
        /// Serde's `toml` integration emits a `$__toml_private_Datetime` struct
        /// with a single `$__toml_private_datetime` string field. Native TOML
        /// encodes datetimes natively instead; Specta's static type graph models
        /// the serde data model, which matches the JSON rendering.
        /// https://github.com/specta-rs/specta/issues/597
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "$__toml_private_datetime",
                    Field::new(str::definition(types)),
                )
                .build()
        }
    }

    struct TomlValue;
    impl Type for TomlValue {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);

            DataType::Enum(Enum {
                variants: vec![
                    (
                        "String".into(),
                        Variant::unnamed()
                            .field(Field::new(str::definition(types)))
                            .build(),
                    ),
                    (
                        "Integer".into(),
                        Variant::unnamed()
                            .field(Field::new(i64::definition(types)))
                            .build(),
                    ),
                    (
                        "Float".into(),
                        Variant::unnamed()
                            .field(Field::new(f64::definition(types)))
                            .build(),
                    ),
                    (
                        "Boolean".into(),
                        Variant::unnamed()
                            .field(Field::new(bool::definition(types)))
                            .build(),
                    ),
                    (
                        "Datetime".into(),
                        Variant::unnamed()
                            .field(Field::new(value::Datetime::definition(types)))
                            .build(),
                    ),
                    (
                        "Array".into(),
                        Variant::unnamed()
                            .field(Field::new(Vec::<Value>::definition(types)))
                            .build(),
                    ),
                    (
                        "Table".into(),
                        Variant::unnamed()
                            .field(Field::new(toml::map::Map::<String, Value>::definition(
                                types,
                            )))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }
};

#[cfg(feature = "ulid1")]
#[cfg_attr(docsrs, doc(cfg(feature = "ulid1")))]
impl_ndt!(ulid1::Ulid as str = inline);

#[cfg(feature = "ulid2")]
#[cfg_attr(docsrs, doc(cfg(feature = "ulid2")))]
impl_ndt!(ulid2::Ulid as str = inline);

#[cfg(feature = "ulid3")]
#[cfg_attr(docsrs, doc(cfg(feature = "ulid3")))]
impl_ndt!(ulid::Ulid as str = inline);

#[cfg(feature = "uuid1")]
#[cfg_attr(docsrs, doc(cfg(feature = "uuid1")))]
impl_ndt!(
    uuid::Uuid as str = inline;
    uuid::fmt::Braced as str = inline;
    uuid::fmt::Hyphenated as str = inline;
    uuid::fmt::Simple as str = inline;
    uuid::fmt::Urn as str = inline;
);

#[cfg(feature = "chrono04")]
#[cfg_attr(docsrs, doc(cfg(feature = "chrono04")))]
#[allow(deprecated)]
const _: () = {
    impl_ndt!(
        chrono::NaiveDateTime as str = inline;
        chrono::NaiveDate as str = inline;
        chrono::NaiveTime as str = inline;
        chrono::Duration as str = inline;
        chrono::FixedOffset as str = inline;
        chrono::Utc as str = inline;
        chrono::Local as str = inline;
        chrono::Weekday as str = inline;
        chrono::Month as str = inline;
        chrono::Date<T> where { T: Type + chrono::TimeZone } as str = inline;
        chrono::DateTime<T> where { T: Type + chrono::TimeZone } as str = inline;
    );
};

#[cfg(feature = "time03")]
#[cfg_attr(docsrs, doc(cfg(feature = "time03")))]
impl_ndt!(
    time::PrimitiveDateTime as str = inline;
    time::OffsetDateTime as str = inline;
    time::Date as str = inline;
    time::UtcDateTime as str = inline;
    time::Time as str = inline;
    time::Duration as str = inline;
    time::UtcOffset as str = inline;
    time::Weekday as str = inline;
    time::Month as str = inline;
);

#[cfg(feature = "jiff1")]
#[cfg_attr(docsrs, doc(cfg(feature = "jiff1")))]
impl_ndt!(
    jiff::Timestamp as str = inline;
    jiff::ZonedDateTime as str = inline;
    jiff::SignedDuration as str = inline;
    jiff::civil::Date as str = inline;
    jiff::civil::Time as str = inline;
    jiff::civil::DateTime as str = inline;
    jiff::civil::ISOWeekDate as str = inline;
    jiff::tz::TimeZone as str = inline;
);

#[cfg(feature = "bigdecimal04")]
#[cfg_attr(docsrs, doc(cfg(feature = "bigdecimal04")))]
impl_ndt!(bigdecimal::BigDecimal as str = inline);

// This assumes the `serde-with-str` feature is enabled. Check #26 for more info.
#[cfg(feature = "rust_decimal1")]
#[cfg_attr(docsrs, doc(cfg(feature = "rust_decimal1")))]
impl_ndt!(rust_decimal::Decimal as str = inline);

#[cfg(feature = "ipnetwork021")]
#[cfg_attr(docsrs, doc(cfg(feature = "ipnetwork021")))]
impl_ndt!(
    ipnetwork::IpNetwork as str = inline;
    ipnetwork::Ipv4Network as str = inline;
    ipnetwork::Ipv6Network as str = inline;
);

#[cfg(feature = "mac_address1")]
#[cfg_attr(docsrs, doc(cfg(feature = "mac_address1")))]
impl_ndt!(mac_address::MacAddress as str = inline);

// The bson implementation bodies are identical across the supported majors, so
// they share one macro. These named types share one keyed identity because their
// wire shape matches in every major: `oid::ObjectId`, `Timestamp`, `Binary`,
// `Regex` and `DbPointer`.
//
// `Bson`, `Document` and `JavaScriptCodeWithScope` are keyed only across 2.x and
// 3.x. In bson 1.x a `Bson` value serializes through its extended-document form:
// `DateTime` becomes a relaxed RFC 3339 string and `Decimal128` becomes
// `{"$numberDecimalBytes": ...}` when the `decimal128` feature is off, while 2.x
// and 3.x always use the canonical `{"$date": {"$numberLong": ...}}` and
// `{"$numberDecimal": ...}` forms. Enabling 1.x alongside 2.x or 3.x therefore
// registers two declarations for those three names, and using both reports the
// exporter's duplicate-name error.
#[cfg(any(feature = "bson1", feature = "bson2", feature = "bson3"))]
macro_rules! bson_decimal128_body {
    (canonical, $types:ident) => {
        Struct::named()
            .field("$numberDecimal", Field::new(str::definition($types)))
            .build()
    };
    (legacy, $types:ident) => {
        Struct::named()
            .field(
                "$numberDecimalBytes",
                Field::new(BsonBinary::definition($types)),
            )
            .build()
    };
}

#[cfg(any(feature = "bson1", feature = "bson2", feature = "bson3"))]
macro_rules! bson_datetime_body {
    (canonical, $types:ident) => {
        Struct::named()
            .field(
                "$date",
                Field::new(
                    Struct::named()
                        .field("$numberLong", Field::new(str::definition($types)))
                        .build(),
                ),
            )
            .build()
    };
    (legacy, $types:ident) => {
        // bson 1.x uses a relaxed RFC 3339 string for in-range dates and the
        // canonical object otherwise. Specta can only describe one shape, so it
        // describes the relaxed form.
        Struct::named()
            .field("$date", Field::new(str::definition($types)))
            .build()
    };
}

#[cfg(any(feature = "bson1", feature = "bson2", feature = "bson3"))]
macro_rules! bson_bodies {
    ($bson:ident, $kind:ident) => {
    impl_ndt!(
        $bson::Decimal128 as BsonDecimal128 = inline;
        $bson::DateTime as BsonDateTime = inline;
    );

    struct BsonObjectId;
    impl Type for BsonObjectId {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field("$oid", Field::new(str::definition(types)))
                .build()
        }
    }

    struct BsonDecimal128;
    impl Type for BsonDecimal128 {
        fn definition(types: &mut Types) -> DataType {
            bson_decimal128_body!($kind, types)
        }
    }

    struct BsonDateTime;
    impl Type for BsonDateTime {
        fn definition(types: &mut Types) -> DataType {
            bson_datetime_body!($kind, types)
        }
    }

    struct BsonTimestamp;
    impl Type for BsonTimestamp {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "$timestamp",
                    Field::new(
                        Struct::named()
                            .field("t", Field::new(u32::definition(types)))
                            .field("i", Field::new(u32::definition(types)))
                            .build(),
                    ),
                )
                .build()
        }
    }

    struct BsonBinary;
    impl Type for BsonBinary {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "$binary",
                    Field::new(
                        Struct::named()
                            .field("base64", Field::new(str::definition(types)))
                            .field("subType", Field::new(str::definition(types)))
                            .build(),
                    ),
                )
                .build()
        }
    }

    struct BsonRegex;
    impl Type for BsonRegex {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "$regularExpression",
                    Field::new(
                        Struct::named()
                            .field("pattern", Field::new(str::definition(types)))
                            .field("options", Field::new(str::definition(types)))
                            .build(),
                    ),
                )
                .build()
        }
    }

    struct BsonJavaScriptCode;
    impl Type for BsonJavaScriptCode {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field("$code", Field::new(str::definition(types)))
                .build()
        }
    }

    struct BsonJavaScriptCodeWithScope;
    impl Type for BsonJavaScriptCodeWithScope {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field("$code", Field::new(str::definition(types)))
                .field("$scope", Field::new($bson::Document::definition(types)))
                .build()
        }
    }

    struct BsonDbPointer;
    impl Type for BsonDbPointer {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "$dbPointer",
                    Field::new(
                        Struct::named()
                            .field("$ref", Field::new(str::definition(types)))
                            .field("$id", Field::new($bson::oid::ObjectId::definition(types)))
                            .build(),
                    ),
                )
                .build()
        }
    }

    struct Bson;
    impl Type for Bson {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);

            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Double".into(),
                        Variant::unnamed()
                            .field(Field::new(f64::definition(types)))
                            .build(),
                    ),
                    (
                        "String".into(),
                        Variant::unnamed()
                            .field(Field::new(str::definition(types)))
                            .build(),
                    ),
                    (
                        "Array".into(),
                        Variant::unnamed()
                            .field(Field::new(Vec::<$bson::Bson>::definition(types)))
                            .build(),
                    ),
                    (
                        "Document".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::Document::definition(types)))
                            .build(),
                    ),
                    (
                        "Boolean".into(),
                        Variant::unnamed()
                            .field(Field::new(bool::definition(types)))
                            .build(),
                    ),
                    ("Null".into(), Variant::unit()),
                    (
                        "RegularExpression".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::Regex::definition(types)))
                            .build(),
                    ),
                    (
                        "JavaScriptCode".into(),
                        Variant::unnamed()
                            .field(Field::new(BsonJavaScriptCode::definition(types)))
                            .build(),
                    ),
                    (
                        "JavaScriptCodeWithScope".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::JavaScriptCodeWithScope::definition(types)))
                            .build(),
                    ),
                    (
                        "Int32".into(),
                        Variant::unnamed()
                            .field(Field::new(i32::definition(types)))
                            .build(),
                    ),
                    (
                        "Int64".into(),
                        Variant::unnamed()
                            .field(Field::new(i64::definition(types)))
                            .build(),
                    ),
                    (
                        "Timestamp".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::Timestamp::definition(types)))
                            .build(),
                    ),
                    (
                        "Binary".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::Binary::definition(types)))
                            .build(),
                    ),
                    (
                        "ObjectId".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::oid::ObjectId::definition(types)))
                            .build(),
                    ),
                    (
                        "DateTime".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::DateTime::definition(types)))
                            .build(),
                    ),
                    (
                        "Symbol".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                Struct::named()
                                    .field("$symbol", Field::new(str::definition(types)))
                                    .build(),
                            ))
                            .build(),
                    ),
                    (
                        "Decimal128".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::Decimal128::definition(types)))
                            .build(),
                    ),
                    (
                        "Undefined".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                Struct::named()
                                    .field("$undefined", Field::new(bool::definition(types)))
                                    .build(),
                            ))
                            .build(),
                    ),
                    (
                        "MaxKey".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                Struct::named()
                                    .field("$maxKey", Field::new(u8::definition(types)))
                                    .build(),
                            ))
                            .build(),
                    ),
                    (
                        "MinKey".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                Struct::named()
                                    .field("$minKey", Field::new(u8::definition(types)))
                                    .build(),
                            ))
                            .build(),
                    ),
                    (
                        "DbPointer".into(),
                        Variant::unnamed()
                            .field(Field::new($bson::DbPointer::definition(types)))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }
    };
}

#[cfg(any(feature = "bson1", feature = "bson2", feature = "bson3"))]
macro_rules! bson_impls {
    ($bson:ident, $version:literal, all) => {
        impl_ndt!(
            @identity_version $version;
            $bson::oid::ObjectId as BsonObjectId = named;
            $bson::Timestamp as BsonTimestamp = named;
            $bson::Binary as BsonBinary = named;
            $bson::Regex as BsonRegex = named;
            $bson::JavaScriptCodeWithScope as BsonJavaScriptCodeWithScope = named;
            $bson::DbPointer as BsonDbPointer = named;
            $bson::Document as PrimitiveMap<String, $bson::Bson> = named;
            $bson::Bson as Bson = named;
        );

        bson_bodies!($bson, canonical);
    };

    ($bson:ident, $version:literal, basic) => {
        impl_ndt!(
            @identity_version $version;
            $bson::oid::ObjectId as BsonObjectId = named;
            $bson::Timestamp as BsonTimestamp = named;
            $bson::Binary as BsonBinary = named;
            $bson::Regex as BsonRegex = named;
            $bson::DbPointer as BsonDbPointer = named;
        );

        impl_ndt!(
            $bson::JavaScriptCodeWithScope as BsonJavaScriptCodeWithScope = named;
            $bson::Document as PrimitiveMap<String, $bson::Bson> = named;
            $bson::Bson as Bson = named;
        );

        bson_bodies!($bson, legacy);
    };
}

#[cfg(feature = "bson1")]
#[cfg_attr(docsrs, doc(cfg(feature = "bson1")))]
const _: () = {
    use bson1 as bson;
    bson_impls!(bson, 1, basic);
};

#[cfg(feature = "bson2")]
#[cfg_attr(docsrs, doc(cfg(feature = "bson2")))]
const _: () = {
    use bson2 as bson;
    bson_impls!(bson, 2, all);

    impl_ndt!(
        bson::Uuid as str = inline;
        bson::RawBsonRef<'a,> as Bson = passthrough;
    );
};

#[cfg(feature = "bson3")]
#[cfg_attr(docsrs, doc(cfg(feature = "bson3")))]
const _: () = {
    bson_impls!(bson, 3, all);

    impl_ndt!(
        bson::Uuid as str = inline;
        bson::Utf8Lossy<T> as T = passthrough;
        bson::RawBsonRef<'a,> as Bson = passthrough;
    );
};

// Technically this can be u64 for formats not marked as human readable in Serde.
// but we have no way of inspecting that as it's runtime. This is the most common output.
#[cfg(feature = "bytesize1")]
#[cfg_attr(docsrs, doc(cfg(feature = "bytesize1")))]
impl_ndt!(bytesize1::ByteSize as String = inline);

#[cfg(feature = "bytesize2")]
#[cfg_attr(docsrs, doc(cfg(feature = "bytesize2")))]
impl_ndt!(bytesize::ByteSize as String = inline);

#[cfg(feature = "uhlc09")]
#[cfg_attr(docsrs, doc(cfg(feature = "uhlc09")))]
const _: () = {
    impl_ndt!(
        uhlc::NTP64 as u64 = inline;
        uhlc::ID as UhlcId = inline;
        uhlc::Timestamp as UhlcTimestamp = inline;
    );

    struct UhlcId;
    impl Type for UhlcId {
        fn definition(types: &mut Types) -> DataType {
            let mut list = List::new(u8::definition(types));
            list.length = Some(16);
            DataType::List(list)
        }
    }

    struct UhlcTimestamp;
    impl Type for UhlcTimestamp {
        fn definition(types: &mut Types) -> DataType {
            DataType::Struct(Struct {
                fields: Fields::Named(NamedFields {
                    fields: vec![
                        (
                            "time".into(),
                            Field {
                                optional: false,
                                deprecated: None,
                                docs: Default::default(),
                                ty: Some(uhlc::NTP64::definition(types)),
                                attributes: Attributes::default(),
                            },
                        ),
                        (
                            "id".into(),
                            Field {
                                optional: false,
                                deprecated: None,
                                docs: Default::default(),
                                ty: Some(uhlc::ID::definition(types)),
                                attributes: Attributes::default(),
                            },
                        ),
                    ],
                }),
                attributes: Attributes::default(),
            })
        }
    }
};

#[cfg(feature = "glam034")]
#[cfg_attr(docsrs, doc(cfg(feature = "glam034")))]
impl_ndt!(
    // Affines
    glam::Affine2 as [f32; 6] = inline;
    glam::Affine3A as [f32; 12] = inline;

    glam::DAffine2 as [f64; 6] = inline;
    glam::DAffine3 as [f64; 12] = inline;

    // Matrices
    glam::Mat2 as [f32; 4] = inline;
    glam::Mat3 as [f32; 9] = inline;
    glam::Mat3A as [f32; 9] = inline;
    glam::Mat4 as [f32; 16] = inline;

    glam::DMat2 as [f64; 4] = inline;
    glam::DMat3 as [f64; 9] = inline;
    glam::DMat4 as [f64; 16] = inline;

    // Quaternions
    glam::Quat as [f32; 4] = inline;

    glam::DQuat as [f64; 4] = inline;

    // Vectors
    glam::Vec2 as [f32; 2] = inline;
    glam::Vec3 as [f32; 3] = inline;
    glam::Vec3A as [f32; 3] = inline;
    glam::Vec4 as [f32; 4] = inline;

    glam::DVec2 as [f64; 2] = inline;
    glam::DVec3 as [f64; 3] = inline;
    glam::DVec4 as [f64; 4] = inline;

    // Implementation for https://docs.rs/glam/latest/glam/bool/index.html
    glam::BVec2 as [bool; 2] = inline;
    glam::BVec3 as [bool; 3] = inline;
    glam::BVec3A as [bool; 3] = inline;
    glam::BVec4 as [bool; 4] = inline;
    glam::BVec4A as [bool; 4] = inline;

    // Implementations for https://docs.rs/glam/latest/glam/i8/index.html
    glam::I8Vec2 as [i8; 2] = inline;
    glam::I8Vec3 as [i8; 3] = inline;
    glam::I8Vec4 as [i8; 4] = inline;

    // Implementations for https://docs.rs/glam/latest/glam/u8/index.html
    glam::U8Vec2 as [u8; 2] = inline;
    glam::U8Vec3 as [u8; 3] = inline;
    glam::U8Vec4 as [u8; 4] = inline;

    // Implementations for https://docs.rs/glam/latest/glam/i16/index.html
    glam::I16Vec2 as [i16; 2] = inline;
    glam::I16Vec3 as [i16; 3] = inline;
    glam::I16Vec4 as [i16; 4] = inline;

    // Implementations for https://docs.rs/glam/latest/glam/u16/index.html
    glam::U16Vec2 as [u16; 2] = inline;
    glam::U16Vec3 as [u16; 3] = inline;
    glam::U16Vec4 as [u16; 4] = inline;

    // Implementations for https://docs.rs/glam/latest/glam/u32/index.html
    glam::UVec2 as [u32; 2] = inline;
    glam::UVec3 as [u32; 3] = inline;
    glam::UVec4 as [u32; 4] = inline;

    // Implementations for https://docs.rs/glam/latest/glam/i32/index.html
    glam::IVec2 as [i32; 2] = inline;
    glam::IVec3 as [i32; 3] = inline;
    glam::IVec4 as [i32; 4] = inline;

    // Implementation for https://docs.rs/glam/latest/glam/i64/index.html
    glam::I64Vec2 as [i64; 2] = inline;
    glam::I64Vec3 as [i64; 3] = inline;
    glam::I64Vec4 as [i64; 4] = inline;

    // Implementation for https://docs.rs/glam/latest/glam/u64/index.html
    glam::U64Vec2 as [u64; 2] = inline;
    glam::U64Vec3 as [u64; 3] = inline;
    glam::U64Vec4 as [u64; 4] = inline;

    // implementation for https://docs.rs/glam/latest/glam/usize/index.html
    glam::USizeVec2 as [usize; 2] = inline;
    glam::USizeVec3 as [usize; 3] = inline;
    glam::USizeVec4 as [usize; 4] = inline;

    // implementation for https://docs.rs/glam/latest/glam/isize/index.html
    glam::ISizeVec2 as [isize; 2] = inline;
    glam::ISizeVec3 as [isize; 3] = inline;
    glam::ISizeVec4 as [isize; 4] = inline;
);

#[cfg(any(feature = "url1", feature = "url2"))]
macro_rules! url_impls {
    ($url:ident) => {
        impl_ndt!(
            $url::Url as str = inline;
            $url::Host as UrlHost = inline;
        );

        struct UrlHost;
        impl Type for UrlHost {
            fn definition(types: &mut Types) -> DataType {
                DataType::Enum(Enum {
                    variants: vec![
                        (
                            "Domain".into(),
                            Variant::unnamed()
                                .field(Field::new(String::definition(types)))
                                .build(),
                        ),
                        (
                            "Ipv4".into(),
                            Variant::unnamed()
                                .field(Field::new(std::net::Ipv4Addr::definition(types)))
                                .build(),
                        ),
                        (
                            "Ipv6".into(),
                            Variant::unnamed()
                                .field(Field::new(std::net::Ipv6Addr::definition(types)))
                                .build(),
                        ),
                    ],
                    attributes: Attributes::default(),
                })
            }
        }
    };
}

#[cfg(feature = "url1")]
#[cfg_attr(docsrs, doc(cfg(feature = "url1")))]
const _: () = {
    use url1 as url;
    url_impls!(url);
};

#[cfg(feature = "url2")]
#[cfg_attr(docsrs, doc(cfg(feature = "url2")))]
const _: () = {
    url_impls!(url);
};

#[cfg(feature = "either1")]
#[cfg_attr(docsrs, doc(cfg(feature = "either1")))]
const _: () = {
    impl_ndt!(either::Either<L, R> as Either<L, R> = named);

    struct Either<L, R>(std::marker::PhantomData<(L, R)>);
    impl<L: Type, R: Type> Type for Either<L, R> {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Left".into(),
                        Variant::unnamed()
                            .field(Field::new(L::definition(types)))
                            .build(),
                    ),
                    (
                        "Right".into(),
                        Variant::unnamed()
                            .field(Field::new(R::definition(types)))
                            .build(),
                    ),
                ],
                attributes: Attributes::default(),
            })
        }
    }
};

#[cfg(feature = "error-stack08")]
#[cfg_attr(docsrs, doc(cfg(feature = "error-stack08")))]
const _: () = {
    impl_ndt!(
        "error_stack" ErrorStackContext as ErrorStackContextInner = named;
        error_stack::Report<> <C> where { C: std::error::Error + Send + Sync + 'static } as ReportInner = named;
    );

    impl<C: std::error::Error + Send + Sync + 'static> Type for error_stack::Report<[C]> {
        fn definition(types: &mut Types) -> DataType {
            error_stack::Report::<C>::definition(types)
        }
    }

    struct ErrorStackContext;

    struct ErrorStackContextInner;
    impl Type for ErrorStackContextInner {
        fn definition(types: &mut Types) -> DataType {
            let attachments = DataType::List(List::new(String::definition(types)));
            let sources = DataType::List(List::new(ErrorStackContext::definition(types)));

            Struct::named()
                .field("context", Field::new(String::definition(types)))
                .field("attachments", Field::new(attachments))
                .field("sources", Field::new(sources))
                .build()
        }
    }

    struct ReportInner;
    impl Type for ReportInner {
        fn definition(types: &mut Types) -> DataType {
            DataType::List(List::new(ErrorStackContext::definition(types)))
        }
    }
};

#[cfg(feature = "bevy_ecs020")]
#[cfg_attr(docsrs, doc(cfg(feature = "bevy_ecs020")))]
impl_ndt!(
    bevy_ecs::entity::Entity as u64 = named;
    bevy_ecs::name::Name as str = named;
    bevy_ecs::hierarchy::ChildOf as bevy_ecs::entity::Entity = named;
    bevy_ecs::entity::EntityHashMap<V> where { V: Type } as PrimitiveMap<bevy_ecs::entity::Entity, V> = named;
    bevy_ecs::entity::EntityHashSet as PrimitiveSet<bevy_ecs::entity::Entity> = named;
    bevy_ecs::entity::EntityIndexMap<V> where { V: Type } as PrimitiveMap<bevy_ecs::entity::Entity, V> = named;
    bevy_ecs::entity::EntityIndexSet as PrimitiveSet<bevy_ecs::entity::Entity> = named;
);

#[cfg(feature = "bevy_input020")]
#[cfg_attr(docsrs, doc(cfg(feature = "bevy_input020")))]
const _: () = {
    impl_ndt!(
        bevy_input::ButtonState as BevyButtonState = named;
        bevy_input::keyboard::KeyboardInput as BevyKeyboardInput = named;
        bevy_input::keyboard::KeyboardFocusLost as BevyKeyboardFocusLost = named;
        bevy_input::keyboard::NativeKeyCode as str = named;
        bevy_input::keyboard::KeyCode as str = named;
        bevy_input::keyboard::NativeKey as str = named;
        bevy_input::keyboard::Key as str = named;
        bevy_input::mouse::MouseButtonInput as BevyMouseButtonInput = named;
        bevy_input::mouse::MouseButton as BevyMouseButton = named;
        bevy_input::mouse::MouseMotion as BevyMouseMotion = named;
        bevy_input::mouse::MouseScrollUnit as BevyMouseScrollUnit = named;
        bevy_input::mouse::MouseWheel as BevyMouseWheel = named;
        bevy_input::mouse::AccumulatedMouseMotion as BevyAccumulatedMouseMotion = named;
        bevy_input::mouse::AccumulatedMouseScroll as BevyAccumulatedMouseScroll = named;
        bevy_input::touch::TouchInput as BevyTouchInput = named;
        bevy_input::touch::ForceTouch as BevyForceTouch = named;
        bevy_input::touch::TouchPhase as BevyTouchPhase = named;
        bevy_input::gestures::PinchGesture as f32 = named;
        bevy_input::gestures::RotationGesture as f32 = named;
        bevy_input::gestures::DoubleTapGesture as BevyDoubleTapGesture = named;
        bevy_input::gestures::PanGesture as [f32; 2] = named;
        bevy_input::gamepad::GamepadEvent as BevyGamepadEvent = named;
        bevy_input::gamepad::RawGamepadEvent as BevyRawGamepadEvent = named;
        bevy_input::gamepad::RawGamepadButtonChangedEvent as BevyRawGamepadButtonChangedEvent = named;
        bevy_input::gamepad::RawGamepadAxisChangedEvent as BevyRawGamepadAxisChangedEvent = named;
        bevy_input::gamepad::GamepadConnectionEvent as BevyGamepadConnectionEvent = named;
        bevy_input::gamepad::GamepadButtonStateChangedEvent as BevyGamepadButtonStateChangedEvent = named;
        bevy_input::gamepad::GamepadButtonChangedEvent as BevyGamepadButtonChangedEvent = named;
        bevy_input::gamepad::GamepadAxisChangedEvent as BevyGamepadAxisChangedEvent = named;
        bevy_input::gamepad::GamepadButton as BevyGamepadButton = named;
        bevy_input::gamepad::GamepadAxis as BevyGamepadAxis = named;
        bevy_input::gamepad::GamepadConnection as BevyGamepadConnection = named;
    );

    struct BevyButtonState;
    impl Type for BevyButtonState {
        fn definition(_: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    ("Pressed".into(), Variant::unit()),
                    ("Released".into(), Variant::unit()),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyKeyboardFocusLost;
    impl Type for BevyKeyboardFocusLost {
        fn definition(_: &mut Types) -> DataType {
            DataType::Struct(Struct {
                fields: Fields::Unit,
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyKeyboardInput;
    impl Type for BevyKeyboardInput {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "key_code",
                    Field::new(bevy_input::keyboard::KeyCode::definition(types)),
                )
                .field(
                    "logical_key",
                    Field::new(bevy_input::keyboard::Key::definition(types)),
                )
                .field(
                    "state",
                    Field::new(bevy_input::ButtonState::definition(types)),
                )
                .field(
                    "text",
                    Field::new(Option::<smol_str::SmolStr>::definition(types)),
                )
                .field("repeat", Field::new(bool::definition(types)))
                .field(
                    "window",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .build()
        }
    }

    struct BevyMouseButtonInput;
    impl Type for BevyMouseButtonInput {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "button",
                    Field::new(bevy_input::mouse::MouseButton::definition(types)),
                )
                .field(
                    "state",
                    Field::new(bevy_input::ButtonState::definition(types)),
                )
                .field(
                    "window",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .build()
        }
    }

    struct BevyMouseButton;
    impl Type for BevyMouseButton {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    ("Left".into(), Variant::unit()),
                    ("Right".into(), Variant::unit()),
                    ("Middle".into(), Variant::unit()),
                    ("Back".into(), Variant::unit()),
                    ("Forward".into(), Variant::unit()),
                    (
                        "Other".into(),
                        Variant::unnamed()
                            .field(Field::new(u16::definition(types)))
                            .build(),
                    ),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyMouseMotion;
    impl Type for BevyMouseMotion {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field("delta", Field::new(<[f32; 2]>::definition(types)))
                .build()
        }
    }

    struct BevyMouseScrollUnit;
    impl Type for BevyMouseScrollUnit {
        fn definition(_: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    ("Line".into(), Variant::unit()),
                    ("Pixel".into(), Variant::unit()),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyMouseWheel;
    impl Type for BevyMouseWheel {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "unit",
                    Field::new(bevy_input::mouse::MouseScrollUnit::definition(types)),
                )
                .field("x", Field::new(f32::definition(types)))
                .field("y", Field::new(f32::definition(types)))
                .field(
                    "window",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "phase",
                    Field::new(bevy_input::touch::TouchPhase::definition(types)),
                )
                .build()
        }
    }

    struct BevyAccumulatedMouseMotion;
    impl Type for BevyAccumulatedMouseMotion {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field("delta", Field::new(<[f32; 2]>::definition(types)))
                .build()
        }
    }

    struct BevyAccumulatedMouseScroll;
    impl Type for BevyAccumulatedMouseScroll {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "unit",
                    Field::new(bevy_input::mouse::MouseScrollUnit::definition(types)),
                )
                .field("delta", Field::new(<[f32; 2]>::definition(types)))
                .build()
        }
    }

    struct BevyTouchInput;
    impl Type for BevyTouchInput {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "phase",
                    Field::new(bevy_input::touch::TouchPhase::definition(types)),
                )
                .field("position", Field::new(<[f32; 2]>::definition(types)))
                .field(
                    "window",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "force",
                    Field::new(Option::<bevy_input::touch::ForceTouch>::definition(types)),
                )
                .field("id", Field::new(u64::definition(types)))
                .build()
        }
    }

    struct BevyForceTouch;
    impl Type for BevyForceTouch {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Calibrated".into(),
                        Variant::named()
                            .field("force", Field::new(f64::definition(types)))
                            .field("max_possible_force", Field::new(f64::definition(types)))
                            .field(
                                "altitude_angle",
                                Field::new(Option::<f64>::definition(types)),
                            )
                            .build(),
                    ),
                    (
                        "Normalized".into(),
                        Variant::unnamed()
                            .field(Field::new(f64::definition(types)))
                            .build(),
                    ),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyTouchPhase;
    impl Type for BevyTouchPhase {
        fn definition(_: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    ("Started".into(), Variant::unit()),
                    ("Moved".into(), Variant::unit()),
                    ("Ended".into(), Variant::unit()),
                    ("Canceled".into(), Variant::unit()),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyDoubleTapGesture;
    impl Type for BevyDoubleTapGesture {
        fn definition(_: &mut Types) -> DataType {
            DataType::Struct(Struct {
                fields: Fields::Unit,
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyGamepadEvent;
    impl Type for BevyGamepadEvent {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Connection".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                bevy_input::gamepad::GamepadConnectionEvent::definition(types),
                            ))
                            .build(),
                    ),
                    (
                        "Button".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                bevy_input::gamepad::GamepadButtonChangedEvent::definition(types),
                            ))
                            .build(),
                    ),
                    (
                        "Axis".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                bevy_input::gamepad::GamepadAxisChangedEvent::definition(types),
                            ))
                            .build(),
                    ),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyRawGamepadEvent;
    impl Type for BevyRawGamepadEvent {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Connection".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                bevy_input::gamepad::GamepadConnectionEvent::definition(types),
                            ))
                            .build(),
                    ),
                    (
                        "Button".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                bevy_input::gamepad::RawGamepadButtonChangedEvent::definition(
                                    types,
                                ),
                            ))
                            .build(),
                    ),
                    (
                        "Axis".into(),
                        Variant::unnamed()
                            .field(Field::new(
                                bevy_input::gamepad::RawGamepadAxisChangedEvent::definition(types),
                            ))
                            .build(),
                    ),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyRawGamepadButtonChangedEvent;
    impl Type for BevyRawGamepadButtonChangedEvent {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "gamepad",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "button",
                    Field::new(bevy_input::gamepad::GamepadButton::definition(types)),
                )
                .field("value", Field::new(f32::definition(types)))
                .build()
        }
    }

    struct BevyRawGamepadAxisChangedEvent;
    impl Type for BevyRawGamepadAxisChangedEvent {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "gamepad",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "axis",
                    Field::new(bevy_input::gamepad::GamepadAxis::definition(types)),
                )
                .field("value", Field::new(f32::definition(types)))
                .build()
        }
    }

    struct BevyGamepadConnectionEvent;
    impl Type for BevyGamepadConnectionEvent {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "gamepad",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "connection",
                    Field::new(bevy_input::gamepad::GamepadConnection::definition(types)),
                )
                .build()
        }
    }

    struct BevyGamepadButtonStateChangedEvent;
    impl Type for BevyGamepadButtonStateChangedEvent {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "entity",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "button",
                    Field::new(bevy_input::gamepad::GamepadButton::definition(types)),
                )
                .field(
                    "state",
                    Field::new(bevy_input::ButtonState::definition(types)),
                )
                .build()
        }
    }

    struct BevyGamepadButtonChangedEvent;
    impl Type for BevyGamepadButtonChangedEvent {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "entity",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "button",
                    Field::new(bevy_input::gamepad::GamepadButton::definition(types)),
                )
                .field(
                    "state",
                    Field::new(bevy_input::ButtonState::definition(types)),
                )
                .field("value", Field::new(f32::definition(types)))
                .build()
        }
    }

    struct BevyGamepadAxisChangedEvent;
    impl Type for BevyGamepadAxisChangedEvent {
        fn definition(types: &mut Types) -> DataType {
            Struct::named()
                .field(
                    "entity",
                    Field::new(bevy_ecs::entity::Entity::definition(types)),
                )
                .field(
                    "axis",
                    Field::new(bevy_input::gamepad::GamepadAxis::definition(types)),
                )
                .field("value", Field::new(f32::definition(types)))
                .build()
        }
    }

    struct BevyGamepadButton;
    impl Type for BevyGamepadButton {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    ("South".into(), Variant::unit()),
                    ("East".into(), Variant::unit()),
                    ("North".into(), Variant::unit()),
                    ("West".into(), Variant::unit()),
                    ("C".into(), Variant::unit()),
                    ("Z".into(), Variant::unit()),
                    ("LeftTrigger".into(), Variant::unit()),
                    ("LeftTrigger2".into(), Variant::unit()),
                    ("RightTrigger".into(), Variant::unit()),
                    ("RightTrigger2".into(), Variant::unit()),
                    ("Select".into(), Variant::unit()),
                    ("Start".into(), Variant::unit()),
                    ("Mode".into(), Variant::unit()),
                    ("LeftThumb".into(), Variant::unit()),
                    ("RightThumb".into(), Variant::unit()),
                    ("DPadUp".into(), Variant::unit()),
                    ("DPadDown".into(), Variant::unit()),
                    ("DPadLeft".into(), Variant::unit()),
                    ("DPadRight".into(), Variant::unit()),
                    (
                        "Other".into(),
                        Variant::unnamed()
                            .field(Field::new(u8::definition(types)))
                            .build(),
                    ),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyGamepadAxis;
    impl Type for BevyGamepadAxis {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    ("LeftStickX".into(), Variant::unit()),
                    ("LeftStickY".into(), Variant::unit()),
                    ("LeftZ".into(), Variant::unit()),
                    ("RightStickX".into(), Variant::unit()),
                    ("RightStickY".into(), Variant::unit()),
                    ("RightZ".into(), Variant::unit()),
                    (
                        "Other".into(),
                        Variant::unnamed()
                            .field(Field::new(u8::definition(types)))
                            .build(),
                    ),
                ],
                attributes: Attributes::default(),
            })
        }
    }

    struct BevyGamepadConnection;
    impl Type for BevyGamepadConnection {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Connected".into(),
                        Variant::named()
                            .field("name", Field::new(String::definition(types)))
                            .field("vendor_id", Field::new(Option::<u16>::definition(types)))
                            .field("product_id", Field::new(Option::<u16>::definition(types)))
                            .build(),
                    ),
                    ("Disconnected".into(), Variant::unit()),
                ],
                attributes: Attributes::default(),
            })
        }
    }
};

#[cfg(feature = "camino1")]
#[cfg_attr(docsrs, doc(cfg(feature = "camino1")))]
impl_ndt!(
    camino::Utf8Path as str = inline;
    camino::Utf8PathBuf as str = inline;
);

#[cfg(feature = "geojson1")]
#[cfg_attr(docsrs, doc(cfg(feature = "geojson1")))]
const _: () = {
    impl_ndt!(
        geojson::Position as [f64] = inline;
        geojson::GeoJson as GeoJson = inline;
        geojson::GeometryValue as GeoJsonGeometryValue = inline;
        geojson::Geometry as GeoJsonGeometry = inline;
        geojson::Feature as GeoJsonFeature = inline;
        geojson::FeatureCollection as GeoJsonFeatureCollection = inline;
        geojson::feature::Id as GeoJsonFeatureId = inline;
    );

    struct GeoJson;
    impl Type for GeoJson {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);

            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Geometry".into(),
                        Variant::unnamed()
                            .field(Field::new(geojson::Geometry::definition(types)))
                            .build(),
                    ),
                    (
                        "Feature".into(),
                        Variant::unnamed()
                            .field(Field::new(geojson::Feature::definition(types)))
                            .build(),
                    ),
                    (
                        "FeatureCollection".into(),
                        Variant::unnamed()
                            .field(Field::new(geojson::FeatureCollection::definition(types)))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }

    struct GeoJsonGeometryValue;
    impl Type for GeoJsonGeometryValue {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:tag", std::string::String::from("type"));

            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Point".into(),
                        Variant::named()
                            .field(
                                "coordinates",
                                Field::new(geojson::PointType::definition(types)),
                            )
                            .build(),
                    ),
                    (
                        "MultiPoint".into(),
                        Variant::named()
                            .field(
                                "coordinates",
                                Field::new(Vec::<geojson::PointType>::definition(types)),
                            )
                            .build(),
                    ),
                    (
                        "LineString".into(),
                        Variant::named()
                            .field(
                                "coordinates",
                                Field::new(geojson::LineStringType::definition(types)),
                            )
                            .build(),
                    ),
                    (
                        "MultiLineString".into(),
                        Variant::named()
                            .field(
                                "coordinates",
                                Field::new(Vec::<geojson::LineStringType>::definition(types)),
                            )
                            .build(),
                    ),
                    (
                        "Polygon".into(),
                        Variant::named()
                            .field(
                                "coordinates",
                                Field::new(geojson::PolygonType::definition(types)),
                            )
                            .build(),
                    ),
                    (
                        "MultiPolygon".into(),
                        Variant::named()
                            .field(
                                "coordinates",
                                Field::new(Vec::<geojson::PolygonType>::definition(types)),
                            )
                            .build(),
                    ),
                    (
                        "GeometryCollection".into(),
                        Variant::named()
                            .field(
                                "geometries",
                                Field::new(Vec::<geojson::Geometry>::definition(types)),
                            )
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }

    struct GeoJsonGeometry;
    impl Type for GeoJsonGeometry {
        fn definition(types: &mut Types) -> DataType {
            let mut value = Field::new(geojson::GeometryValue::definition(types));
            value.attributes.insert("serde:field:flatten", true);

            let mut foreign_members = Field::new(Option::<geojson::JsonObject>::definition(types));
            foreign_members
                .attributes
                .insert("serde:field:flatten", true);

            Struct::named()
                .field(
                    "bbox",
                    Field::new(Option::<geojson::Bbox>::definition(types)),
                )
                .field("value", value)
                .field("foreign_members", foreign_members)
                .build()
        }
    }

    struct GeoJsonFeature;
    impl Type for GeoJsonFeature {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:tag", std::string::String::from("type"));

            let mut foreign_members = Field::new(Option::<geojson::JsonObject>::definition(types));
            foreign_members
                .attributes
                .insert("serde:field:flatten", true);

            DataType::Struct(Struct {
                fields: Fields::Named(NamedFields {
                    fields: vec![
                        (
                            "bbox".into(),
                            Field::new(Option::<geojson::Bbox>::definition(types)),
                        ),
                        (
                            "geometry".into(),
                            Field::new(Option::<geojson::Geometry>::definition(types)),
                        ),
                        (
                            "id".into(),
                            Field::new(Option::<geojson::feature::Id>::definition(types)),
                        ),
                        (
                            "properties".into(),
                            Field::new(Option::<geojson::JsonObject>::definition(types)),
                        ),
                        ("foreign_members".into(), foreign_members),
                    ],
                }),
                attributes,
            })
        }
    }

    struct GeoJsonFeatureCollection;
    impl Type for GeoJsonFeatureCollection {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:tag", std::string::String::from("type"));

            let mut foreign_members = Field::new(Option::<geojson::JsonObject>::definition(types));
            foreign_members
                .attributes
                .insert("serde:field:flatten", true);

            DataType::Struct(Struct {
                fields: Fields::Named(NamedFields {
                    fields: vec![
                        (
                            "bbox".into(),
                            Field::new(Option::<geojson::Bbox>::definition(types)),
                        ),
                        (
                            "features".into(),
                            Field::new(Vec::<geojson::Feature>::definition(types)),
                        ),
                        ("foreign_members".into(), foreign_members),
                    ],
                }),
                attributes,
            })
        }
    }

    struct GeoJsonFeatureId;
    impl Type for GeoJsonFeatureId {
        fn definition(types: &mut Types) -> DataType {
            let mut attributes = Attributes::default();
            attributes.insert("serde:container:untagged", true);

            DataType::Enum(Enum {
                variants: vec![
                    (
                        "String".into(),
                        Variant::unnamed()
                            .field(Field::new(str::definition(types)))
                            .build(),
                    ),
                    (
                        "Number".into(),
                        Variant::unnamed()
                            .field(Field::new(serde_json::Number::definition(types)))
                            .build(),
                    ),
                ],
                attributes,
            })
        }
    }
};

#[cfg(all(test, feature = "bson2", feature = "bson3"))]
mod bson_major_tests {
    use crate::Types;

    #[test]
    fn several_majors_export_one_declaration() {
        let bson_location = |types: &Types| {
            types
                .into_unsorted_iter()
                .find(|ndt| ndt.name == "Bson")
                .unwrap()
                .location
        };

        let v2 = Types::default().register::<bson2::Bson>();
        let v3 = Types::default().register::<bson::Bson>();
        let v2_location = bson_location(&v2);
        let v3_location = bson_location(&v3);
        assert_ne!(v2_location, v3_location);

        let types = Types::default()
            .register::<bson::Bson>()
            .register::<bson2::Bson>();

        let declarations = types
            .into_unsorted_iter()
            .filter(|ndt| ndt.ty.is_some() && ndt.name == "Bson")
            .collect::<Vec<_>>();
        assert_eq!(declarations.len(), 1);
        assert_eq!(declarations[0].location, v3_location);
    }
}

#[cfg(all(test, feature = "bson1", feature = "bson3"))]
mod bson1_major_tests {
    use crate::Types;

    #[test]
    fn bson1_and_3_keep_separate_declarations() {
        // bson 1's `Bson`, `Document` and `JavaScriptCodeWithScope` have a
        // different wire shape, so they do not share the 2.x/3.x key.
        let v3 = Types::default().register::<bson::Bson>();
        let v3_object_id = v3
            .into_unsorted_iter()
            .find(|ndt| ndt.ty.is_some() && ndt.name == "ObjectId")
            .unwrap()
            .location;

        for bson1_first in [false, true] {
            let types = if bson1_first {
                Types::default()
                    .register::<bson1::Bson>()
                    .register::<bson::Bson>()
            } else {
                Types::default()
                    .register::<bson::Bson>()
                    .register::<bson1::Bson>()
            };

            let declarations = types
                .into_unsorted_iter()
                .filter(|ndt| ndt.ty.is_some() && ndt.name == "Bson")
                .collect::<Vec<_>>();
            assert_eq!(declarations.len(), 2);
            // Their `DateTime` and `Decimal128` bodies describe each major.
            assert_ne!(declarations[0].ty, declarations[1].ty);

            // Types whose shape does match still converge on version 3.
            let object_ids = types
                .into_unsorted_iter()
                .filter(|ndt| ndt.ty.is_some() && ndt.name == "ObjectId")
                .collect::<Vec<_>>();
            assert_eq!(object_ids.len(), 1);
            assert_eq!(object_ids[0].location, v3_object_id);
        }
    }
}

#[cfg(all(test, feature = "url1", feature = "url2"))]
mod url_major_tests {
    use crate::Types;

    #[test]
    fn inline_majors_do_not_conflict() {
        let types = Types::default()
            .register::<url::Url>()
            .register::<url1::Url>();

        // Both implementations are inline, so they register only hidden
        // entries, which every exporter's duplicate-name check ignores.
        assert_eq!(
            types
                .into_sorted_iter()
                .filter(|ndt| ndt.ty.is_some())
                .count(),
            0
        );
        assert_eq!(
            types
                .into_unsorted_iter()
                .filter(|ndt| ndt.name == "Url")
                .count(),
            2
        );
    }
}
