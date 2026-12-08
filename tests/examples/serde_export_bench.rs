//! Times TypeScript export of a generated graph through both serde formats.
//!
//! Run with `cargo run --release -p specta-tests --example serde_export_bench`.
//! Each line prints the median of the runs, what one export allocates (count,
//! bytes and peak live heap above what was live before it) and a hash of the
//! output, so two builds can be compared for speed, memory and byte-identical
//! output. The hash is
//! only stable across builds made with the same Rust toolchain. The graph is
//! exported twice: once with fields whose shape differs between directions,
//! which makes `PhasesFormat` split most declarations, and once with only
//! renames, which it can share between directions.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    borrow::Cow,
    hash::{DefaultHasher, Hash, Hasher},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use specta::{
    Format, Types,
    datatype::{
        DataType, Enum, Field, Generic, GenericDefinition, List, NamedDataType, Primitive, Struct,
        Variant,
    },
};
use specta_typescript::Typescript;

const STRUCTS: usize = 2_000;
const ENUMS: usize = 200;
const GENERICS: usize = 20;
const RUNS: usize = 8;

/// Counts allocations, allocated bytes and the live heap's high-water mark.
struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow_live(by: usize) {
    let live = LIVE.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        grow_live(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(new_size, Ordering::Relaxed);
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        grow_live(new_size);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// What one export allocated.
struct Memory {
    allocations: usize,
    bytes: usize,
    peak: usize,
}

fn measure_memory(format: &dyn Format, types: &Types) -> Memory {
    let (allocations, bytes) = (
        ALLOCATIONS.load(Ordering::Relaxed),
        BYTES.load(Ordering::Relaxed),
    );
    let live = LIVE.load(Ordering::Relaxed);
    PEAK.store(live, Ordering::Relaxed);
    drop(
        Typescript::default()
            .export(types, format)
            .expect("the generated graph exports"),
    );
    Memory {
        allocations: ALLOCATIONS.load(Ordering::Relaxed) - allocations,
        bytes: BYTES.load(Ordering::Relaxed) - bytes,
        peak: PEAK.load(Ordering::Relaxed) - live,
    }
}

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

fn graph(directional: bool) -> Types {
    let mut types = Types::default();
    let mut rng = Rng(0x5EED);
    let t = Generic::new("T".into());

    let generics = (0..GENERICS)
        .map(|i| {
            let mut ndt = NamedDataType::new(format!("Generic{i}"));
            ndt.generics = Cow::Owned(vec![GenericDefinition::new("T".into(), None)]);
            ndt.ty = Some(
                Struct::named()
                    .field("value", Field::new(t.clone().into()))
                    .field("label", Field::new(Primitive::str.into()))
                    .build(),
            );
            types.declare(ndt)
        })
        .collect::<Vec<_>>();

    // Declare every struct first so fields can reference any of them.
    let structs = (0..STRUCTS)
        .map(|i| types.declare(NamedDataType::new(format!("Struct{i:04}"))))
        .collect::<Vec<_>>();

    let enums = (0..ENUMS)
        .map(|i| {
            let payload = structs[rng.next(STRUCTS)].reference(vec![]);
            {
                let mut ndt = NamedDataType::new(format!("Enum{i:03}"));
                let mut enm = Enum::default();
                enm.variants = vec![
                    ("Unit".into(), Variant::unit()),
                    (
                        "Tuple".into(),
                        Variant::unnamed().field(Field::new(payload.into())).build(),
                    ),
                    (
                        "Named".into(),
                        Variant::named()
                            .field("id", Field::new(Primitive::u32.into()))
                            .build(),
                    ),
                ];
                if i % 4 == 0 {
                    enm.attributes
                        .insert("serde:container:tag", "type".to_string());
                }
                ndt.ty = Some(enm.into());
                types.declare(ndt)
            }
        })
        .collect::<Vec<_>>();

    let mut field_lists = Vec::with_capacity(STRUCTS);
    for i in 0..STRUCTS {
        let fields = (0..6)
            .map(|f| {
                let ty: DataType = match rng.next(6) {
                    0 => Primitive::str.into(),
                    1 => DataType::Nullable(Box::new(Primitive::i32.into())),
                    2 => List::new(structs[rng.next(STRUCTS)].reference(vec![]).into()).into(),
                    3 => enums[rng.next(ENUMS)].reference(vec![]).into(),
                    4 => generics[rng.next(GENERICS)]
                        .reference(vec![(
                            t.clone(),
                            structs[rng.next(STRUCTS)].reference(vec![]).into(),
                        )])
                        .into(),
                    _ => structs[rng.next(STRUCTS)].reference(vec![]).into(),
                };
                let mut field = Field::new(ty);
                match (i + f) % 10 {
                    0 => {
                        let name = format!("renamed_{f}");
                        field
                            .attributes
                            .insert("serde:field:rename_serialize", name.clone());
                        field
                            .attributes
                            .insert("serde:field:rename_deserialize", name);
                    }
                    1 if directional => field.attributes.insert("serde:field:default", true),
                    2 if directional => field.attributes.insert(
                        "serde:field:skip_serializing_if",
                        "Option::is_none".to_string(),
                    ),
                    _ => {}
                }
                (format!("field_{f}"), field)
            })
            .collect::<Vec<_>>();
        field_lists.push(Some(fields));
    }

    types.for_each_named_mut(|ndt| {
        let Some(index) = ndt
            .name
            .strip_prefix("Struct")
            .and_then(|i| i.parse::<usize>().ok())
        else {
            return;
        };
        let fields = field_lists[index]
            .take()
            .expect("one field list per struct");
        let mut strct = fields
            .into_iter()
            .fold(Struct::named(), |strct, (name, field)| {
                strct.field(name, field)
            })
            .build();
        if index % 5 == 0
            && let DataType::Struct(strct) = &mut strct
        {
            for key in [
                "serde:container:rename_all_serialize",
                "serde:container:rename_all_deserialize",
            ] {
                strct.attributes.insert(key, "camelCase".to_string());
            }
        }
        ndt.ty = Some(strct);
    });

    types
}

fn time(format: &dyn Format, types: &Types) -> (Duration, u64) {
    let mut hash = 0;
    let mut runs = (0..=RUNS)
        .map(|_| {
            let start = Instant::now();
            let output = Typescript::default()
                .export(types, format)
                .expect("the generated graph exports");
            let elapsed = start.elapsed();
            let mut hasher = DefaultHasher::new();
            output.hash(&mut hasher);
            hash = hasher.finish();
            elapsed
        })
        // The first run warms caches and allocations.
        .skip(1)
        .collect::<Vec<_>>();
    runs.sort();
    (runs[RUNS / 2], hash)
}

fn main() {
    for (graph_name, types) in [("directional", graph(true)), ("renames only", graph(false))] {
        for (name, format) in [
            ("specta_serde::Format", &specta_serde::Format as &dyn Format),
            ("specta_serde::PhasesFormat", &specta_serde::PhasesFormat),
        ] {
            let (median, hash) = time(format, &types);
            let memory = measure_memory(format, &types);
            println!(
                "{graph_name}, {name}: {median:?}, {} allocs, {} bytes, {} peak (output {hash:016x})",
                memory.allocations, memory.bytes, memory.peak
            );
        }
    }
}
