//! Counts allocations for resolving a realistic command surface repeatedly.
//!
//! Downstream collectors such as tauri-specta call `T::definition(&mut types)`
//! once per argument and result of every command. Real applications repeat the
//! same handful of types across many commands, so the second and later calls
//! re-resolve types that are already registered.
//!
//! Run with `cargo run --release -p specta-tests --example definition_reuse_bench`.
//! The first section resolves every type once into a fresh `Types` (the first
//! registration). The second resolves the same set 45 times into the same
//! collection, which is what a collector like tauri-specta does. The final
//! section isolates each resolver, so it is clear which shapes allocate.
//!
//! Allocation counts are deterministic. Timings are the median of several runs
//! and only meaningful on an otherwise idle machine; compare builds made with
//! the same toolchain.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    collections::HashMap,
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use serde::Serialize;
use specta::{Type, Types, datatype::DataType};
use specta_typescript::Typescript;

/// A counting wrapper around the system allocator.
struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(new_size, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

// A compact command surface: newtypes, structs, a generic declaration, enums,
// and the containers a signature usually wraps them in.
#[derive(Type, Serialize)]
struct UserId(u32);

#[derive(Type, Serialize)]
struct User {
    id: UserId,
    name: String,
    tags: Vec<String>,
    metadata: HashMap<String, String>,
}

#[derive(Type, Serialize)]
struct Page<T> {
    items: Vec<T>,
    total: u32,
    next: Option<String>,
}

#[derive(Type, Serialize)]
#[allow(dead_code)]
enum Status {
    Active,
    Suspended { reason: String },
    Deleted,
}

#[derive(Type, Serialize)]
#[allow(dead_code)]
enum AppError {
    NotFound { id: UserId },
    Internal(String),
}

#[derive(Type, Serialize)]
struct Node {
    value: String,
    children: Vec<Node>,
}

// A custom multi-parameter declaration, so the benchmark also covers a generic
// reference with more than one argument.
#[derive(Type, Serialize)]
struct Tagged<T, M> {
    value: T,
    meta: M,
}

type Resolver = fn(&mut Types) -> DataType;

const RESOLVERS: &[(&str, Resolver)] = &[
    ("UserId", <UserId as Type>::definition),
    ("User", <User as Type>::definition),
    ("Status", <Status as Type>::definition),
    ("AppError", <AppError as Type>::definition),
    ("Node", <Node as Type>::definition),
    ("Page<User>", <Page<User> as Type>::definition),
    ("Page<UserId>", <Page<UserId> as Type>::definition),
    ("Option<User>", <Option<User> as Type>::definition),
    ("Vec<String>", <Vec<String> as Type>::definition),
    (
        "HashMap<String, User>",
        <HashMap<String, User> as Type>::definition,
    ),
    (
        "Result<Page<User>, AppError>",
        <Result<Page<User>, AppError> as Type>::definition,
    ),
    (
        "Tagged<UserId, Vec<String>>",
        <Tagged<UserId, Vec<String>> as Type>::definition,
    ),
];

const REPEATS: usize = 45;

fn measure(f: impl FnOnce()) -> (usize, usize, Duration) {
    ALLOCATIONS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    let start = Instant::now();
    f();
    let elapsed = start.elapsed();
    (
        ALLOCATIONS.load(Ordering::Relaxed),
        BYTES.load(Ordering::Relaxed),
        elapsed,
    )
}

fn resolve_all(types: &mut Types) {
    for (_, resolve) in RESOLVERS {
        black_box(resolve(types));
    }
}

fn median(mut runs: Vec<Duration>) -> Duration {
    runs.sort();
    runs[runs.len() / 2]
}

/// The exported text, so a before/after build can be checked for identical
/// output. The hash is only stable across builds with the same toolchain.
fn output_hash(types: &Types) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};

    let output = Typescript::default()
        .export(types, specta_serde::Format)
        .expect("the generated graph exports");
    let mut hasher = DefaultHasher::new();
    output.hash(&mut hasher);
    hasher.finish()
}

fn main() {
    // First registration: every declaration and every dependency is built.
    let mut types = Types::default();
    let (first_allocs, first_bytes, first_time) = measure(|| resolve_all(&mut types));
    println!(
        "first resolution:           {first_allocs:>6} allocs, {first_bytes:>7} bytes, {first_time:?}"
    );

    // Repeated resolution: what a downstream collector does across commands.
    let (repeat_allocs, repeat_bytes, repeat_time) = measure(|| {
        for _ in 0..REPEATS {
            resolve_all(&mut types);
        }
    });
    println!(
        "{REPEATS} repeated resolutions: {repeat_allocs:>6} allocs, {repeat_bytes:>7} bytes, {repeat_time:?}"
    );

    // Report the median time as well, since a single pass is noisy.
    let timed = (0..5)
        .map(|_| {
            let mut types = types.clone();
            measure(|| {
                for _ in 0..REPEATS {
                    resolve_all(&mut types);
                }
            })
            .2
        })
        .collect();
    println!(
        "median of 5 timed passes:   {:>6}                       {:?}",
        "",
        median(timed)
    );

    println!("output hash: {:#018x}", output_hash(&types));

    // Per-resolver breakdown, after the declaration is registered. This shows
    // which shapes still pay for a repeated use.
    println!(
        "
per resolver, {REPEATS} repeated calls:"
    );
    for (name, resolve) in RESOLVERS {
        let (allocs, bytes, time) = measure(|| {
            for _ in 0..REPEATS {
                black_box(resolve(&mut types));
            }
        });
        println!("  {name:<34} {allocs:>5} allocs {bytes:>7} bytes {time:?}");
    }

    // Guard the benchmark graph against accidental changes: the same
    // declarations must still be registered after all those repeats.
    assert_eq!(
        types.named_len(),
        11,
        "the repeated resolution registered new declarations"
    );
}
