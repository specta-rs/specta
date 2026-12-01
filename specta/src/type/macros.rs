macro_rules! _impl_primitives {
    ($($i:ident)+) => {$(
        impl Type for $i {
            fn definition(_: &mut Types) -> DataType {
                DataType::Primitive(datatype::Primitive::$i)
            }
        }
    )+};
}

macro_rules! _impl_tuple {
    ( impl $($i:ident),* ) => {
        #[allow(non_snake_case)]
        impl<$($i: Type),*> Type for ($($i,)*) {
            fn definition(_types: &mut Types) -> DataType {
                DataType::Tuple(datatype::Tuple {
                    elements: vec![$(_types.define::<$i>()),*],
                })
            }
        }
    };
    ( $i2:ident $(, $i:ident)* ) => {
        impl_tuple!(impl $($i),* );
        impl_tuple!($($i),*);
    };
    () => {};
}

macro_rules! _impl_ndt {
    () => {};

    // A block of named entries sharing one identity key.
    //
    // Used when several majors of a crate map to the same wire shape: the
    // highest version provides the declaration and the others are references to
    // it. Only non-generic `named` entries are supported; an entry with its own
    // parameters, or a block whose shape differs per major, stays unkeyed.
    (
        @identity_version $version:literal;
        $(
            $head:ident :: $( $tail:ident )::+ as $as_ty:ty = named
        );+ $(;)?
    ) => {
        $(
            impl Type for $head :: $( $tail )::+ {
                fn definition(types: &mut Types) -> DataType {
                    impl_ndt!(@keyed_definition $version [$head :: $( $tail )::+], $as_ty, types)
                }
            }
        )+
    };

    (@keyed_definition $version:literal [$($ty:tt)*], $as_ty:ty, $types:ident) => {{
        static __SPECTA_GENERICS: &[$crate::datatype::GenericDefinition] = &[];

        let (__specta_build_ty, __specta_build_reference_ty) =
            impl_ndt!(@builders false, false [] $as_ty);

        $types.define_instantiation_params(
            $crate::Identity::Key {
                key: impl_ndt!(@key $($ty)*),
                version: $version,
            },
            impl_ndt!(@type_name $($ty)*),
            impl_ndt!(@module_path $($ty)*),
            __SPECTA_GENERICS,
            "",
            ::core::option::Option::None,
            &[],
            &[],
            false,
            false,
            false,
            __specta_build_ty,
            __specta_build_reference_ty,
        )
    }};

    // Marker identity for one `impl Type` block.
    (@identity [$($label:tt)*]) => {
        $crate::Identity::Impl {
            marker: ::core::any::TypeId::of::<__SpectaMarker>(),
            // Only used in diagnostics; the path is already absolute.
            label: stringify!($($label)*),
        }
    };

    // Multiple types
    (
        $module_path:literal $ty:ident
        $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)?
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $module_path $ty
            $(< $( $lifetime, )* $( $generic ),* >)?
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? >
        < $( $impl_generic:ident ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $( $specta_generic ),* >
            < $( $impl_generic ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? >
        < $first_impl_generic:ident, $second_impl_generic:ident, $third_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $( $specta_generic ),* >
            < $first_impl_generic, $second_impl_generic, $third_impl_generic, $( const $const_generic : $const_ty ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? >
        < $first_impl_generic:ident, $second_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $( $specta_generic ),* >
            < $first_impl_generic, $second_impl_generic, $( const $const_generic : $const_ty ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? >
        < $first_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+, $( $rest_impl_generic:ident ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $( $specta_generic ),* >
            < $first_impl_generic, $( const $const_generic : $const_ty, )* $( $rest_impl_generic ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? >
        < $impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $( $specta_generic ),* >
            < $impl_generic, $( const $const_generic : $const_ty ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $( const $const_generic:ident : $const_ty:ty ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $( const $const_generic : $const_ty ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $( const $const_generic:ident : $const_ty:ty ),+, $( $rest_impl_generic:ident ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $( const $const_generic : $const_ty, )* $( $rest_impl_generic ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $head:ident :: $( $tail:ident )::+ < $impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? >
        $( where { $($bounds:tt)* } )?
        as $as_ty:ty = $kind:ident;
        $($rest:tt)*
    ) => {
        impl_ndt!(@single
            $head :: $( $tail )::+ < $impl_generic, $( const $const_generic : $const_ty ),* >
            $( where { $($bounds)* } )?
            as $as_ty = $kind
        );
        impl_ndt!($($rest)*);
    };
    (
        $(
            $head:ident :: $( $tail:ident )::+
            $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)?
            $( where { $($bounds:tt)* } )?
            as $as_ty:ty = $kind:ident
        );+ $(;)?
    ) => {
        $(
            impl_ndt!(@single
                $head :: $( $tail )::+
                $(< $( $lifetime, )* $( $generic ),* >)?
                $( where { $($bounds)* } )?
                as $as_ty = $kind
            );
        )+
    };

    // Single type
    (@single $module_path:literal $ty:ident $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(@kind inline $module_path $ty $(< $( $lifetime, )* $( $generic ),* >)? $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $module_path:literal $ty:ident $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(@kind passthrough $module_path $ty $(< $( $lifetime, )* $( $generic ),* >)? $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $module_path:literal $ty:ident $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? $( where { $($bounds:tt)* } )? as $as_ty:ty = named) => {
        impl_ndt!(@kind named $module_path $ty $(< $( $lifetime, )* $( $generic ),* >)? $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $( $impl_generic:ident ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [$( $specta_generic ),*] [$( $impl_generic, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $( $impl_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $( $impl_generic:ident ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [$( $specta_generic ),*] [$( $impl_generic, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $( $impl_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $( $impl_generic:ident ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = named) => {
        impl_ndt!(false, false [$( $specta_generic ),*] [$( $impl_generic, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $( $impl_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $first_impl_generic:ident, $second_impl_generic:ident, $third_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [$( $specta_generic ),*] [$first_impl_generic, $second_impl_generic, $third_impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $first_impl_generic, $second_impl_generic, $third_impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $first_impl_generic:ident, $second_impl_generic:ident, $third_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [$( $specta_generic ),*] [$first_impl_generic, $second_impl_generic, $third_impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $first_impl_generic, $second_impl_generic, $third_impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $first_impl_generic:ident, $second_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [$( $specta_generic ),*] [$first_impl_generic, $second_impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $first_impl_generic, $second_impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $first_impl_generic:ident, $second_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [$( $specta_generic ),*] [$first_impl_generic, $second_impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $first_impl_generic, $second_impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $first_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+, $( $rest_impl_generic:ident ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [$( $specta_generic ),*] [$first_impl_generic, $( const $const_generic : $const_ty, )* $( $rest_impl_generic, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $first_impl_generic, $( $const_generic, )* $( $rest_impl_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $first_impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+, $( $rest_impl_generic:ident ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [$( $specta_generic ),*] [$first_impl_generic, $( const $const_generic : $const_ty, )* $( $rest_impl_generic, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $first_impl_generic, $( $const_generic, )* $( $rest_impl_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [$( $specta_generic ),*] [$impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( $specta_generic:ident ),* $(,)? > < $impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [$( $specta_generic ),*] [$impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $( $specta_generic ),* >] [< $impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [] [$( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [] [< $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [] [$( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [] [< $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( const $const_generic:ident : $const_ty:ty ),+, $( $rest_impl_generic:ident ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [] [$( const $const_generic : $const_ty, )* $( $rest_impl_generic, )*] [$head :: $( $tail )::+] [] [< $( $const_generic, )* $( $rest_impl_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $( const $const_generic:ident : $const_ty:ty ),+, $( $rest_impl_generic:ident ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [] [$( const $const_generic : $const_ty, )* $( $rest_impl_generic, )*] [$head :: $( $tail )::+] [] [< $( $const_generic, )* $( $rest_impl_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(true, false [$impl_generic] [$impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $impl_generic >] [< $impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ < $impl_generic:ident, $( const $const_generic:ident : $const_ty:ty ),+ $(,)? > $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(false, true [$impl_generic] [$impl_generic, $( const $const_generic : $const_ty, )*] [$head :: $( $tail )::+] [< $impl_generic >] [< $impl_generic, $( $const_generic ),* >] $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? $( where { $($bounds:tt)* } )? as $as_ty:ty = inline) => {
        impl_ndt!(@kind inline $head :: $( $tail )::+ $(< $( $lifetime, )* $( $generic ),* >)? $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? $( where { $($bounds:tt)* } )? as $as_ty:ty = passthrough) => {
        impl_ndt!(@kind passthrough $head :: $( $tail )::+ $(< $( $lifetime, )* $( $generic ),* >)? $( where { $($bounds)* } )? as $as_ty);
    };
    (@single $head:ident :: $( $tail:ident )::+ $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? $( where { $($bounds:tt)* } )? as $as_ty:ty = named) => {
        impl_ndt!(@kind named $head :: $( $tail )::+ $(< $( $lifetime, )* $( $generic ),* >)? $( where { $($bounds)* } )? as $as_ty);
    };

    (@kind inline $($tokens:tt)*) => {
        impl_ndt!(true, false $($tokens)*);
    };
    (@kind passthrough $($tokens:tt)*) => {
        impl_ndt!(false, true $($tokens)*);
    };
    (@kind named $($tokens:tt)*) => {
        impl_ndt!(false, false $($tokens)*);
    };

    // Base implementation. Providing a where clause opts out of automatic Type bounds so
    // callers can use non-Specta impl generics.
    ($inline:tt, $container:tt $module_path:literal $ty:ident $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? where { $($bounds:tt)* } as $as_ty:ty) => {
        impl<$( $( $lifetime, )* $( $generic ),* )?> Type for $ty $(< $( $lifetime, )* $( $generic ),* >)?
        where
            $($bounds)*
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body false impl_ndt!(@identity [$ty $(< $( $generic ),* >)?]), [$( $( $generic ),* )?], [$ty $(< $( $generic ),* >)?], $module_path, $inline, $container, $as_ty, types)
            }
        }
    };
    ($inline:tt, $container:tt $module_path:literal $ty:ident $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? as $as_ty:ty) => {
        impl<$( $( $lifetime, )* $( $generic ),* )?> Type for $ty $(< $( $lifetime, )* $( $generic ),* >)?
        where
            $(
                $( $generic: Type, )*
            )?
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body true impl_ndt!(@identity [$ty $(< $( $generic ),* >)?]), [$( $( $generic ),* )?], [$ty $(< $( $generic ),* >)?], $module_path, $inline, $container, $as_ty, types)
            }
        }
    };
    ($inline:tt, $container:tt $head:ident :: $( $tail:ident )::+ $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? where { $($bounds:tt)* } as $as_ty:ty) => {
        impl<$( $( $lifetime, )* $( $generic ),* )?> Type for $head :: $( $tail )::+ $(< $( $lifetime, )* $( $generic ),* >)?
        where
            $($bounds)*
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body false impl_ndt!(@identity [$head::$( $tail )::+ $(< $( $generic ),* >)?]), [$( $( $generic ),* )?], [$head :: $( $tail )::+ $(< $( $generic ),* >)?], impl_ndt!(@module_path $head :: $( $tail )::+), $inline, $container, $as_ty, types)
            }
        }
    };
    ($inline:tt, $container:tt $head:ident :: $( $tail:ident )::+ $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? as $as_ty:ty) => {
        impl<$( $( $lifetime, )* $( $generic ),* )?> Type for $head :: $( $tail )::+ $(< $( $lifetime, )* $( $generic ),* >)?
        where
            $(
                $( $generic: Type, )*
            )?
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body true impl_ndt!(@identity [$head::$( $tail )::+ $(< $( $generic ),* >)?]), [$( $( $generic ),* )?], [$head :: $( $tail )::+ $(< $( $generic ),* >)?], impl_ndt!(@module_path $head :: $( $tail )::+), $inline, $container, $as_ty, types)
            }
        }
    };

    // Base implementation for types with const generics. Const generics are part of the Rust
    // implementation but not Specta generic definitions.
    ($inline:tt, $container:tt [$($generic:ident),*] [$($impl_generics:tt)*] [$($ty:tt)*] [$($specta_generics:tt)*] [$($ty_generics:tt)*] where { $($bounds:tt)* } as $as_ty:ty) => {
        impl<$($impl_generics)*> Type for $($ty)* $($ty_generics)*
        where
            $($bounds)*
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body_const false impl_ndt!(@identity [$($ty)* $($ty_generics)*]), [$($generic),*], [$($ty)* $($specta_generics)*], impl_ndt!(@module_path $($ty)*), $inline, $container, $as_ty, types)
            }
        }
    };
    ($inline:tt, $container:tt [$($generic:ident),*] [$($impl_generics:tt)*] [$($ty:tt)*] [$($specta_generics:tt)*] [$($ty_generics:tt)*] as $as_ty:ty) => {
        impl<$($impl_generics)*> Type for $($ty)* $($ty_generics)*
        where
            $($generic: Type,)*
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body_const true impl_ndt!(@identity [$($ty)* $($ty_generics)*]), [$($generic),*], [$($ty)* $($specta_generics)*], impl_ndt!(@module_path $($ty)*), $inline, $container, $as_ty, types)
            }
        }
    };

    (@definition_body $typed_generics:tt $identity:expr, [$($generic:ident),*], [$($type_name:tt)*], $module_path:expr, $inline:tt, $container:tt, $as_ty:ty, $types:ident) => {{
        impl_ndt!(@definition_body_inner false, $typed_generics $identity, [$($generic),*], [$($type_name)*], $module_path, $inline, $container, $as_ty, $types)
    }};
    (@definition_body_const $typed_generics:tt $identity:expr, [$($generic:ident),*], [$($type_name:tt)*], $module_path:expr, $inline:tt, $container:tt, $as_ty:ty, $types:ident) => {{
        impl_ndt!(@definition_body_inner true, $typed_generics $identity, [$($generic),*], [$($type_name)*], $module_path, $inline, $container, $as_ty, $types)
    }};

    // Helpers for determining NDT name
    (@definition_body_inner $has_const_param:literal, $typed_generics:tt $identity:expr, [$($generic:ident),*], [$($type_name:tt)*], $module_path:expr, $inline:tt, $container:tt, $as_ty:ty, $types:ident) => {{
        // One marker per macro expansion. Items in a function body cannot use
        // the enclosing generics, so a generic type has one marker for all of
        // its instantiations. Two expansions of a `macro_rules!` that emits an
        // impl get distinct markers, so their declarations never merge.
        #[allow(dead_code, non_camel_case_types)]
        struct __SpectaMarker;

        // Shared by every monomorphisation of this `definition`: a static inside
        // a generic function is one item, so a `&'static [GenericDefinition]`
        // costs the instantiation two loads instead of an array, a `Cow` and
        // their drop glue.
        static __SPECTA_GENERICS: &[$crate::datatype::GenericDefinition] = &[
            $(
                $crate::datatype::GenericDefinition::new(
                    ::std::borrow::Cow::Borrowed(stringify!($generic)),
                    None,
                ),
            )*
        ];

        let (__specta_build_ty, __specta_build_reference_ty) =
            impl_ndt!(@builders $inline, $container [$($generic),*] $as_ty);

        // Everything except the concrete `define` calls is shared by every
        // instantiation, so it lives in `Types::define_instantiation_params`
        // instead of being monomorphised once per concrete argument. The
        // parameter table is `&'static` data plus one `fn` pointer per
        // parameter, so a `Vec<X>` instantiation builds an array of words
        // instead of a `(Generic, DataType)` array, a `Cow` and an
        // `Option<Deprecated>` and the drop glue of all three.
        $types.define_instantiation_params(
            $identity,
            impl_ndt!(@type_name $($type_name)*),
            $module_path,
            __SPECTA_GENERICS,
            "",
            ::core::option::Option::None,
            impl_ndt!(@params $typed_generics, $inline [$($generic),*]),
            &[$(::std::any::type_name::<$generic>()),*],
            $has_const_param,
            $inline,
            $container,
            __specta_build_ty,
            __specta_build_reference_ty,
        )
    }};

    // The instantiation values of an implementation's parameters.
    //
    // An `inline` implementation with a `where` clause (only `Cow` today) does
    // not resolve its parameters at all: its reference always reports the
    // declaration's own `Generic` placeholders. The two flags arrive in the
    // order `typed_generics, inline`.
    (@params false, true [$($generic:ident),*]) => {
        &[$($crate::InstantiationParam::Generic {
            name: stringify!($generic),
        }),*]
    };
    (@params $typed_generics:tt, $inline:tt [$($generic:ident),*]) => {
        &[$($crate::InstantiationParam::Resolved {
            name: stringify!($generic),
            identity: ::std::any::type_name::<$generic>(),
            definition: <$generic as $crate::Type>::definition,
        }),*]
    };

    // The two datatype builders: the one used for inline expansion resolves the
    // concrete arguments, and the one filling the canonical `NamedDataType::ty`
    // of a named definition resolves them through placeholder types that shadow
    // the parameters of the generated `definition` (and so must be in their own
    // scope).
    //
    // Both are the function item `Types::define::<..>` rather than a closure
    // around it: the method is monomorphised either way (it is what resolves the
    // datatype), and the function item adds no closure body or `call_once` shim
    // of its own.
    (@builders false, false [$($generic:ident),*] $as_ty:ty) => {
        (
            $crate::Types::define::<$as_ty>,
            {
                $(
                    #[allow(dead_code)]
                    pub(crate) struct $generic;
                    impl Type for $generic {
                        fn definition(_: &mut Types) -> DataType {
                            $crate::datatype::Generic::new(
                                ::std::borrow::Cow::Borrowed(stringify!($generic))
                            ).into()
                        }
                    }
                )*

                $crate::Types::define::<$as_ty>
            },
        )
    };
    (@builders $inline:tt, $container:tt [$($generic:ident),*] $as_ty:ty) => {
        // Inline and passthrough definitions use the same datatype for both the
        // inline expansion and the reference (the named kind above is the one
        // that needs a placeholder-scoped second body), so one function serves
        // both arguments.
        ($crate::Types::define::<$as_ty>, $crate::Types::define::<$as_ty>)
    };

    // Helpers for determining NDT name
    (@type_name $head:ident :: $( $tail:ident )::+ $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)?) => {
        impl_ndt!(@type_name $( $tail )::+ $(< $( $lifetime, )* $( $generic ),* >)?)
    };
    (@type_name $name:ident $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)?) => {
        stringify!($name)
    };

    // Helpers for determining the shared identity key, which is the canonical
    // Rust path without spaces.
    (@key $head:ident :: $name:ident) => {
        concat!(stringify!($head), "::", stringify!($name))
    };
    (@key $head:ident :: $next:ident :: $( $tail:ident )::+) => {
        concat!(
            stringify!($head),
            "::",
            impl_ndt!(@key $next :: $( $tail )::+)
        )
    };

    // Helpers for determining NDT module path
    (@module_path $head:ident :: $name:ident) => {
        stringify!($head)
    };
    (@module_path $head:ident :: $next:ident :: $( $tail:ident )::+) => {
        concat!(
            stringify!($head),
            "::",
            impl_ndt!(@module_path $next :: $( $tail )::+)
        )
    };
}

#[allow(unused_imports)]
pub(crate) use _impl_ndt as impl_ndt;
pub(crate) use _impl_primitives as impl_primitives;
pub(crate) use _impl_tuple as impl_tuple;

#[cfg(test)]
mod tests {
    use super::impl_ndt;
    use crate::{
        Type, Types,
        datatype::{DataType, NamedReferenceType, Primitive, Reference},
    };

    struct NamedWrapper<T>(T);
    struct InlineWrapper<T>(T);
    struct StringAlias<T>(T);
    struct Unused;

    impl_ndt!(
        "specta::type::macros::tests" NamedWrapper<T> where { T: Type } as T = named;
        "specta::type::macros::tests" InlineWrapper<T> where { T: Type } as T = inline;
        "specta::type::macros::tests" StringAlias<T> where { T: Type } as str = inline;
    );

    impl Type for Unused {
        fn definition(_: &mut Types) -> DataType {
            panic!("unused inline generic should not be resolved");
        }
    }

    #[test]
    fn named_where_clause_impl_uses_concrete_reference_generics() {
        let mut types = Types::default();
        let data_type = NamedWrapper::<u32>::definition(&mut types);
        assert!(matches!(
            data_type,
            DataType::Reference(Reference::Named(_))
        ));
        let DataType::Reference(Reference::Named(reference)) = data_type else {
            return;
        };
        assert!(matches!(
            reference.inner,
            NamedReferenceType::Reference { .. }
        ));
        let NamedReferenceType::Reference { generics, .. } = reference.inner else {
            return;
        };

        assert_eq!(generics.len(), 1);
        assert_eq!(generics[0].1, DataType::Primitive(Primitive::u32));
    }

    #[test]
    fn inline_where_clause_impl_only_resolves_generics_used_by_the_alias() {
        fn inline_data_type(data_type: DataType) -> DataType {
            let DataType::Reference(Reference::Named(reference)) = data_type else {
                panic!("expected a named inline reference");
            };
            let NamedReferenceType::Inline { dt, .. } = reference.inner else {
                panic!("expected an inline reference");
            };
            *dt
        }

        let mut types = Types::default();

        assert_eq!(
            inline_data_type(InlineWrapper::<u32>::definition(&mut types)),
            DataType::Primitive(Primitive::u32)
        );
        assert_eq!(
            inline_data_type(inline_data_type(
                InlineWrapper::<InlineWrapper<u32>>::definition(&mut types),
            )),
            DataType::Primitive(Primitive::u32)
        );
        assert_eq!(
            inline_data_type(StringAlias::<Unused>::definition(&mut types)),
            DataType::Primitive(Primitive::str)
        );
    }
}
