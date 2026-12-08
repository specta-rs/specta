//! Times TypeScript export of graphs whose declaration bodies are deeply
//! nested, so a single formatting walk touches many structural nodes.
//!
//! `serde_export_bench` uses shallow bodies: six fields, at most two levels
//! deep. There, both an exporter's own walk and the unified `Types::format`
//! walk in `specta` call `Format::map_type` about once per declaration, so the
//! two builds look alike. Nesting containers inside a body makes the unified
//! walk call `map_type` once per *node*, and every call still clones,
//! validates and rewrites that node's subtree. This example builds that graph
//! so the difference shows up both in the call count and in the export time.
//!
//! Run with `cargo run --release -p specta-tests --example serde_export_bench_deep`.
//!
//! On the branch this was added to, the `nested` graph calls `map_type`
//! 62,000 times and exports in about 24 ms with `PhasesFormat`; on `main` the
//! same graph calls it 2,000 times and exports in about 13 ms. The outputs are
//! byte-identical, so the difference is traversal, not rendering.
//!
//! Each graph is exported through both serde formats. A line reports the
//! median export time of the measured runs, the number of `map_type` calls,
//! and the median time spent inside them. Totals come from an uninstrumented
//! run; the count and the time inside `map_type` come from separate runs with
//! a wrapper around the format (the time is inflated by the clock reads, one
//! per call). The output hash is printed so two builds can be checked for
//! byte-identical output; it is only stable across builds made with the same
//! Rust toolchain.

use std::{
    borrow::Cow,
    cell::Cell,
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

use specta::{
    Format, FormatError, Types,
    datatype::{DataType, Enum, Field, List, Map, NamedDataType, Primitive, Struct, Variant},
};
use specta_typescript::Typescript;

const DECLARATIONS: usize = 2_000;
/// References stay inside this many declarations: `specta-serde`'s validation
/// follows named references, and a long chain of them overflows the stack, so
/// the graph keeps its reference chains short.
const REFERENCE_WINDOW: usize = 64;
const RUNS: usize = 8;

/// A small deterministic generator, so every build sees the same graph.
struct Rng(u64);

impl Rng {
    fn next(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % bound
    }
}

/// Wraps another format to report how often `map_type` ran and, optionally,
/// how long it took.
struct Counting<F> {
    inner: F,
    timed: bool,
    calls: Cell<usize>,
    nanos: Cell<u128>,
}

impl<F: Format> Counting<F> {
    fn new(inner: F, timed: bool) -> Self {
        Self {
            inner,
            timed,
            calls: Cell::new(0),
            nanos: Cell::new(0),
        }
    }
}

impl<F: Format> Format for Counting<F> {
    fn map_types<'a>(&'a self, types: &'a Types) -> Result<Cow<'a, Types>, FormatError> {
        self.inner.map_types(types)
    }

    fn map_type<'a>(
        &'a self,
        types: &'a Types,
        dt: &'a DataType,
    ) -> Result<Cow<'a, DataType>, FormatError> {
        let start = self.timed.then(Instant::now);
        let formatted = self.inner.map_type(types, dt);
        if let Some(start) = start {
            self.nanos
                .set(self.nanos.get() + start.elapsed().as_nanos());
        }
        self.calls.set(self.calls.get() + 1);
        formatted
    }
}

/// `depth` containers around `leaf`, alternating the kinds so the walk sees a
/// realistic mix of nullable, list and map nodes.
fn nested(depth: usize, leaf: DataType) -> DataType {
    if depth == 0 {
        return leaf;
    }
    match depth % 4 {
        0 => DataType::Nullable(Box::new(nested(depth - 1, leaf))),
        1 => List::new(nested(depth - 1, leaf)).into(),
        2 => Map::new(Primitive::str.into(), nested(depth - 1, leaf)).into(),
        _ => DataType::Nullable(Box::new(nested(depth - 1, leaf))),
    }
}

#[derive(Clone, Copy)]
enum Shape {
    /// Structs whose fields are deeply nested containers.
    Nested,
    /// Enums with unit, tuple and struct variants, each payload nested.
    Enums,
    /// Nested structs with directional field attributes, so `PhasesFormat`
    /// splits most declarations into serialize and deserialize twins.
    Phased,
}

impl Shape {
    fn name(self) -> &'static str {
        match self {
            Self::Nested => "nested",
            Self::Enums => "enums",
            Self::Phased => "phased",
        }
    }
}

fn graph(shape: Shape) -> Types {
    let mut types = Types::default();
    let mut rng = Rng(0x5EED);

    let declarations = (0..DECLARATIONS)
        .map(|i| types.declare(NamedDataType::new(format!("Type{i:04}"))))
        .collect::<Vec<_>>();

    let mut bodies = Vec::with_capacity(DECLARATIONS);
    for _ in 0..DECLARATIONS {
        let mut target = || -> DataType {
            declarations[rng.next(REFERENCE_WINDOW)]
                .reference(vec![])
                .into()
        };
        let body: DataType = match shape {
            Shape::Nested | Shape::Phased => {
                let mut strct = Struct::named();
                for field_index in 0..3 {
                    let mut field = Field::new(nested(7, target()));
                    if matches!(shape, Shape::Phased) && field_index == 0 {
                        field.attributes.insert("serde:field:default", true);
                        field.attributes.insert(
                            "serde:field:skip_serializing_if",
                            "Option::is_none".to_string(),
                        );
                    }
                    strct = strct.field(format!("field_{field_index}"), field);
                }
                strct.build()
            }
            Shape::Enums => {
                let mut enm = Enum::default();
                enm.variants.push(("Unit".into(), Variant::unit()));
                enm.variants.push((
                    "Tuple".into(),
                    Variant::unnamed()
                        .field(Field::new(nested(4, target())))
                        .build(),
                ));
                let mut variant = Variant::named();
                for field_index in 0..3 {
                    variant = variant.field(
                        format!("field_{field_index}"),
                        Field::new(nested(5, target())),
                    );
                }
                enm.variants.push(("Named".into(), variant.build()));
                enm.into()
            }
        };
        bodies.push(Some(body));
    }

    types.for_each_named_mut(|ndt| {
        let Some(index) = ndt
            .name
            .strip_prefix("Type")
            .and_then(|index| index.parse::<usize>().ok())
        else {
            return;
        };
        ndt.ty = bodies[index].take();
    });

    types
}

fn export(format: &dyn Format, types: &Types) -> String {
    Typescript::default()
        .export(types, format)
        .expect("the generated graph exports")
}

/// Median export time of `RUNS` measured runs, plus a hash of the output.
fn total(format: &dyn Format, types: &Types) -> (Duration, u64) {
    let mut runs = (0..=RUNS)
        .map(|_| {
            let start = Instant::now();
            let output = export(format, types);
            (start.elapsed(), output)
        })
        // The first run warms caches and allocations.
        .skip(1)
        .collect::<Vec<_>>();
    let mut hasher = DefaultHasher::new();
    runs.last().expect("at least one run").1.hash(&mut hasher);
    runs.sort_by_key(|(elapsed, _)| *elapsed);
    (runs[RUNS / 2].0, hasher.finish())
}

/// How often the format's `map_type` ran for one export.
fn map_type_calls(format: &dyn Format, types: &Types) -> usize {
    let counted = Counting::new(format, false);
    export(&counted, types);
    counted.calls.get()
}

/// Median time spent inside the format's `map_type` for one export.
///
/// Reading the clock on every call adds overhead, so this overstates the real
/// cost; use it to attribute time, not as a total.
fn time_in_map_type(format: &dyn Format, types: &Types) -> Duration {
    let mut runs = (0..=RUNS)
        .map(|_| {
            let counted = Counting::new(format, true);
            export(&counted, types);
            Duration::from_nanos(counted.nanos.get() as u64)
        })
        .skip(1)
        .collect::<Vec<_>>();
    runs.sort();
    runs[RUNS / 2]
}

fn main() {
    for shape in [Shape::Nested, Shape::Enums, Shape::Phased] {
        let types = graph(shape);
        for (name, format) in [
            ("specta_serde::Format", &specta_serde::Format as &dyn Format),
            ("specta_serde::PhasesFormat", &specta_serde::PhasesFormat),
        ] {
            let (elapsed, hash) = total(format, &types);
            println!(
                "{}, {name}: {elapsed:?} total, {} map_type calls, {:?} in map_type (output {hash:016x})",
                shape.name(),
                map_type_calls(format, &types),
                time_in_map_type(format, &types),
            );
        }
    }
}
