use std::{any::type_name, marker::PhantomData};

use crate::{
    Type, Types,
    datatype::{self, DataType, List},
    r#type::macros::*,
};

/// A type argument of a built-in implementation: its `type_name` and
/// `definition`, which is what [`Types::define`] resolves.
type Arg = (&'static str, fn(&mut Types) -> DataType);

// The generic implementations below hand their type arguments to these
// non-generic helpers, so each instantiation (one per element type a crate
// uses, like every `Vec<MyType>`) compiles one call instead of the datatype
// construction, its cleanup path and a `Types::define::<T>` of its own. The
// `type_name` and `definition` are separate parameters rather than an `Arg`
// because a tuple argument is passed through memory, which costs each caller
// more than the call it replaces.

/// A list of the element. A fixed `length` is dropped while a declaration
/// with const parameters is being built: see `Types::has_const_params`.
fn list(
    types: &mut Types,
    name: &'static str,
    f: fn(&mut Types) -> DataType,
    unique: bool,
    length: Option<usize>,
) -> DataType {
    let mut list = List::new(types.define_with(name, f));
    list.unique = unique;
    if !types.has_const_params {
        list.length = length;
    }
    DataType::List(list)
}

fn map(
    types: &mut Types,
    key: &'static str,
    key_f: fn(&mut Types) -> DataType,
    value: &'static str,
    value_f: fn(&mut Types) -> DataType,
) -> DataType {
    let key = types.define_with(key, key_f);
    let value = types.define_with(value, value_f);
    DataType::Map(datatype::Map::new(key, value))
}

fn tuple(types: &mut Types, elements: &[Arg]) -> DataType {
    DataType::Tuple(datatype::Tuple {
        elements: elements
            .iter()
            .map(|&(name, f)| types.define_with(name, f))
            .collect(),
    })
}

impl_primitives!(
    i8 i16 i32 i64 i128 isize
    u8 u16 u32 u64 u128 usize
    f32 f64
    bool char
    str
);

#[cfg(is_nightly)]
#[cfg_attr(docsrs, doc(cfg(is_nightly)))]
impl Type for f16 {
    fn definition(_: &mut Types) -> DataType {
        DataType::Primitive(datatype::Primitive::f16)
    }
}

#[cfg(is_nightly)]
#[cfg_attr(docsrs, doc(cfg(is_nightly)))]
impl Type for f128 {
    fn definition(_: &mut Types) -> DataType {
        DataType::Primitive(datatype::Primitive::f128)
    }
}

// Technically we only support 12-tuples but the `T13` is required due to how the macro works
impl_tuple!(T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13);

#[allow(dead_code)]
pub(crate) struct PrimitiveSet<T>(PhantomData<T>);
impl<T: Type> Type for PrimitiveSet<T> {
    fn definition(types: &mut Types) -> DataType {
        list(types, type_name::<T>(), T::definition, true, None)
    }
}

#[allow(dead_code)]
pub(crate) struct PrimitiveMap<K, V>(PhantomData<K>, PhantomData<V>);
impl<K: Type, V: Type> Type for PrimitiveMap<K, V> {
    fn definition(types: &mut Types) -> DataType {
        map(
            types,
            type_name::<K>(),
            K::definition,
            type_name::<V>(),
            V::definition,
        )
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
const _: () = {
    use crate::datatype::{Enum, Field};

    impl_ndt!(
        std::string::String as str = inline;

        // Non-unique sets
        std::vec::Vec<T> as [T] = passthrough;
        std::collections::VecDeque<T> as [T] = passthrough;
        std::collections::BinaryHeap<T> as [T] = passthrough;
        std::collections::LinkedList<T> as [T] = passthrough;

        // Unique sets
        std::collections::HashSet<T> as PrimitiveSet<T> = passthrough;
        std::collections::BTreeSet<T> as PrimitiveSet<T> = passthrough;

        // Maps
        std::collections::HashMap<K, V> as PrimitiveMap<K, V> = passthrough;
        std::collections::BTreeMap<K, V> as PrimitiveMap<K, V> = passthrough;

        // Containers
        std::boxed::Box<T> where { T: Type + ?Sized } as T = passthrough;
        std::rc::Rc<T> where { T: Type + ?Sized } as T = passthrough;
        std::sync::Arc<T> where { T: Type + ?Sized } as T = passthrough;
        std::cell::Cell<T> where { T: Type + ?Sized } as T = passthrough;
        std::cell::RefCell<T> where { T: Type + ?Sized } as T = passthrough;

        std::sync::Mutex<T> where { T: Type + ?Sized } as T = passthrough;
        std::sync::RwLock<T> where { T: Type + ?Sized } as T = passthrough;

        // Serde serializes C strings with `serialize_bytes`, so they are a byte
        // list on the wire rather than a UTF-8 string.
        // https://github.com/specta-rs/specta/issues/597
        std::ffi::CString as [u8] = inline;
        std::ffi::CStr as [u8] = inline;
    );

    // Serde's `OsStr`/`OsString` encoding is platform specific: on Unix the value
    // is the externally tagged `Unix` newtype variant holding the raw bytes, and
    // on Windows it is `Windows` holding UTF-16 code units. Neither is a UTF-8
    // string, so each platform gets its own shape.
    // https://github.com/specta-rs/specta/issues/597
    #[cfg(unix)]
    const _: () = {
        impl Type for std::ffi::OsString {
            fn definition(types: &mut Types) -> DataType {
                DataType::Enum(Enum {
                    variants: vec![(
                        "Unix".into(),
                        datatype::Variant::unnamed()
                            .field(Field::new(<[u8]>::definition(types)))
                            .build(),
                    )],
                    attributes: Default::default(),
                })
            }
        }

        impl Type for std::ffi::OsStr {
            fn definition(types: &mut Types) -> DataType {
                <std::ffi::OsString as Type>::definition(types)
            }
        }
    };

    #[cfg(windows)]
    const _: () = {
        impl Type for std::ffi::OsString {
            fn definition(types: &mut Types) -> DataType {
                DataType::Enum(Enum {
                    variants: vec![(
                        "Windows".into(),
                        datatype::Variant::unnamed()
                            .field(Field::new(<[u16]>::definition(types)))
                            .build(),
                    )],
                    attributes: Default::default(),
                })
            }
        }

        impl Type for std::ffi::OsStr {
            fn definition(types: &mut Types) -> DataType {
                <std::ffi::OsString as Type>::definition(types)
            }
        }
    };

    // Serde has no `Serialize` for `OsStr`/`OsString` on this target, so there is
    // no wire shape to mirror. Keep the historical `str` mapping so `#[derive(Type)]`
    // on these types keeps compiling (it does not depend on Serde).
    #[cfg(not(any(unix, windows)))]
    const _: () = {
        impl_ndt!(
            std::ffi::OsString as str = inline;
            std::ffi::OsStr as str = inline;
        );
    };

    impl_ndt!(
        std::path::Path as str = inline;
        std::path::PathBuf as str = inline;

        std::net::IpAddr as str = inline;
        std::net::Ipv4Addr as str = inline;
        std::net::Ipv6Addr as str = inline;

        std::net::SocketAddr as str = inline;
        std::net::SocketAddrV4 as str = inline;
        std::net::SocketAddrV6 as str = inline;

        std::sync::atomic::AtomicBool as bool = inline;
        std::sync::atomic::AtomicI8 as i8 = inline;
        std::sync::atomic::AtomicI16 as i16 = inline;
        std::sync::atomic::AtomicI32 as i32 = inline;
        std::sync::atomic::AtomicIsize as isize = inline;
        std::sync::atomic::AtomicU8 as u8 = inline;
        std::sync::atomic::AtomicU16 as u16 = inline;
        std::sync::atomic::AtomicU32 as u32 = inline;
        std::sync::atomic::AtomicUsize as usize = inline;
        std::sync::atomic::AtomicI64 as i64 = inline;
        std::sync::atomic::AtomicU64 as u64 = inline;

        std::num::NonZeroU8 as u8 = inline;
        std::num::NonZeroU16 as u16 = inline;
        std::num::NonZeroU32 as u32 = inline;
        std::num::NonZeroU64 as u64 = inline;
        std::num::NonZeroUsize as usize = inline;
        std::num::NonZeroI8 as i8 = inline;
        std::num::NonZeroI16 as i16 = inline;
        std::num::NonZeroI32 as i32 = inline;
        std::num::NonZeroI64 as i64 = inline;
        std::num::NonZeroIsize as isize = inline;
        std::num::NonZeroU128 as u128 = inline;
        std::num::NonZeroI128 as i128 = inline;

        // Serde are cringe so this is how it is :(
        std::ops::Range<T> as BaseRange<T> = named;
        std::ops::RangeInclusive<T> as BaseRange<T> = named;

        std::time::SystemTime as BaseSystemTime = named;
        std::time::Duration as BaseDuration = named;

        std::convert::Infallible as BaseInfallible = inline;
        std::marker::PhantomData<T> as () = inline;
        std::borrow::Cow<'a, T> where { T: Type + ?Sized + ToOwned + 'a } as T = inline;

        std::result::Result<T, E> as BaseResult<T, E> = named;
    );

    struct BaseInfallible;
    impl Type for BaseInfallible {
        fn definition(_: &mut Types) -> DataType {
            // Serde does no support `Infallible` as it can't be constructed as a `&self` method is uncallable on it.
            DataType::Enum(Enum::default())
        }
    }

    struct BaseSystemTime;
    impl Type for BaseSystemTime {
        fn definition(types: &mut Types) -> DataType {
            datatype::Struct::named()
                .field(
                    "secs_since_epoch",
                    Field::new(<u64 as crate::Type>::definition(types)),
                )
                .field(
                    "nanos_since_epoch",
                    Field::new(<u32 as crate::Type>::definition(types)),
                )
                .build()
        }
    }

    struct BaseDuration;
    impl Type for BaseDuration {
        fn definition(types: &mut Types) -> DataType {
            datatype::Struct::named()
                .field("secs", Field::new(<u64 as crate::Type>::definition(types)))
                .field("nanos", Field::new(<u32 as crate::Type>::definition(types)))
                .build()
        }
    }

    struct BaseRange<T>(PhantomData<T>);
    impl<T: Type> Type for BaseRange<T> {
        fn definition(types: &mut Types) -> DataType {
            let ty = types.define::<T>();
            datatype::Struct::named()
                .field("start", Field::new(ty.clone()))
                .field("end", Field::new(ty))
                .build()
        }
    }

    struct BaseResult<T, E>(PhantomData<T>, PhantomData<E>);
    impl<T: Type, E: Type> Type for BaseResult<T, E> {
        fn definition(types: &mut Types) -> DataType {
            DataType::Enum(Enum {
                variants: vec![
                    (
                        "Ok".into(),
                        datatype::Variant::unnamed()
                            .field(Field::new(types.define::<T>()))
                            .build(),
                    ),
                    (
                        "Err".into(),
                        datatype::Variant::unnamed()
                            .field(Field::new(types.define::<E>()))
                            .build(),
                    ),
                ],
                attributes: Default::default(),
            })
        }
    }
};

#[cfg(feature = "tokio1")]
#[cfg_attr(docsrs, doc(cfg(feature = "tokio1")))]
impl_ndt!(
    tokio::sync::Mutex<T> where { T: Type + ?Sized } as T = passthrough;
    tokio::sync::RwLock<T> where { T: Type + ?Sized } as T = passthrough;
);

impl<T: Type + ?Sized> Type for &T {
    fn definition(types: &mut Types) -> DataType {
        types.define_with(type_name::<T>(), T::definition)
    }
}

impl<T: Type> Type for [T] {
    fn definition(types: &mut Types) -> DataType {
        list(types, type_name::<T>(), T::definition, false, None)
    }
}

impl<const N: usize, T: Type> Type for [T; N] {
    fn definition(types: &mut Types) -> DataType {
        // Refer to the documentation for `Types::has_const_params` to understand
        // why `list` can drop the length. If you wanna force it use
        // `specta_utils::FixedArray<N, T>` instead.
        list(types, type_name::<T>(), T::definition, false, Some(N))
    }
}

impl<T: Type> Type for Option<T> {
    fn definition(types: &mut Types) -> DataType {
        nullable(types, type_name::<T>(), T::definition)
    }
}

fn nullable(types: &mut Types, name: &'static str, f: fn(&mut Types) -> DataType) -> DataType {
    DataType::Nullable(Box::new(types.define_with(name, f)))
}
