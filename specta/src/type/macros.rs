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
            fn definition(types: &mut Types) -> DataType {
                $crate::r#type::impls::tuple(
                    types,
                    &[$((::std::any::type_name::<$i>(), <$i as Type>::definition)),*],
                )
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
                impl_ndt!(@definition_body false stringify!($ty $(< $( $generic ),* >)?), [$( $( $generic ),* )?], [$ty $(< $( $generic ),* >)?], $module_path, $inline, $container, $as_ty, types)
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
                impl_ndt!(@definition_body true stringify!($ty $(< $( $generic ),* >)?), [$( $( $generic ),* )?], [$ty $(< $( $generic ),* >)?], $module_path, $inline, $container, $as_ty, types)
            }
        }
    };
    ($inline:tt, $container:tt $head:ident :: $( $tail:ident )::+ $(< $( $lifetime:lifetime, )* $( $generic:ident ),* $(,)? >)? where { $($bounds:tt)* } as $as_ty:ty) => {
        impl<$( $( $lifetime, )* $( $generic ),* )?> Type for $head :: $( $tail )::+ $(< $( $lifetime, )* $( $generic ),* >)?
        where
            $($bounds)*
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body false stringify!($head::$( $tail )::+ $(< $( $generic ),* >)?), [$( $( $generic ),* )?], [$head :: $( $tail )::+ $(< $( $generic ),* >)?], impl_ndt!(@module_path $head :: $( $tail )::+), $inline, $container, $as_ty, types)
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
                impl_ndt!(@definition_body true stringify!($head::$( $tail )::+ $(< $( $generic ),* >)?), [$( $( $generic ),* )?], [$head :: $( $tail )::+ $(< $( $generic ),* >)?], impl_ndt!(@module_path $head :: $( $tail )::+), $inline, $container, $as_ty, types)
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
                impl_ndt!(@definition_body_const false stringify!($($ty)* $($ty_generics)*), [$($generic),*], [$($ty)* $($specta_generics)*], impl_ndt!(@module_path $($ty)*), $inline, $container, $as_ty, types)
            }
        }
    };
    ($inline:tt, $container:tt [$($generic:ident),*] [$($impl_generics:tt)*] [$($ty:tt)*] [$($specta_generics:tt)*] [$($ty_generics:tt)*] as $as_ty:ty) => {
        impl<$($impl_generics)*> Type for $($ty)* $($ty_generics)*
        where
            $($generic: Type,)*
        {
            fn definition(types: &mut Types) -> DataType {
                impl_ndt!(@definition_body_const true stringify!($($ty)* $($ty_generics)*), [$($generic),*], [$($ty)* $($specta_generics)*], impl_ndt!(@module_path $($ty)*), $inline, $container, $as_ty, types)
            }
        }
    };

    (@definition_body $typed_generics:tt $sentinel:expr, [$($generic:ident),*], [$($type_name:tt)*], $module_path:expr, $inline:tt, $container:tt, $as_ty:ty, $types:ident) => {{
        impl_ndt!(@definition_body_inner false, $typed_generics $sentinel, [$($generic),*], [$($type_name)*], $module_path, $inline, $container, $as_ty, $types)
    }};
    (@definition_body_const $typed_generics:tt $sentinel:expr, [$($generic:ident),*], [$($type_name:tt)*], $module_path:expr, $inline:tt, $container:tt, $as_ty:ty, $types:ident) => {{
        impl_ndt!(@definition_body_inner true, $typed_generics $sentinel, [$($generic),*], [$($type_name)*], $module_path, $inline, $container, $as_ty, $types)
    }};

    // Helpers for determining NDT name
    (@definition_body_inner $has_const_param:literal, $typed_generics:tt $sentinel:expr, [$($generic:ident),*], [$($type_name:tt)*], $module_path:expr, $inline:tt, $container:tt, $as_ty:ty, $types:ident) => {{
        // Everything that does not depend on the concrete arguments, shared by
        // every monomorphisation of this `definition`: a static inside a generic
        // function is one item, so a generic type has one identity across all of
        // its instantiations while two expansions of a `macro_rules!` that emits
        // an impl get distinct statics and never merge. Each instantiation passes
        // one reference to it instead of all of its fields individually, and the
        // embedded `Id` (`AtomicU8`) avoids a `TypeId::of` monomorphisation.
        static __SPECTA_DECLARATION: $crate::types::BuiltinDeclaration =
            $crate::types::BuiltinDeclaration {
                id: $crate::__internal::Id::new("", $sentinel),
                name: impl_ndt!(@type_name $($type_name)*),
                module_path: $module_path,
                generics: &[
                    $(
                        $crate::datatype::GenericDefinition::new(
                            ::std::borrow::Cow::Borrowed(stringify!($generic)),
                            None,
                        ),
                    )*
                ],
                has_const_param: $has_const_param,
                inline: $inline,
                passthrough: $container,
            };

        let (__specta_build_ty, __specta_build_reference_ty) =
            impl_ndt!(@builders $inline, $container [$($generic),*] $as_ty);

        // Everything except the concrete `define` calls is shared by every
        // instantiation, so it lives in `Types::define_builtin` instead of being
        // monomorphised once per concrete argument.
        $types.define_builtin(
            &__SPECTA_DECLARATION,
            impl_ndt!(@params $typed_generics, $inline [$($generic),*]),
            $crate::types::BuiltinBody::Custom(__specta_build_ty, __specta_build_reference_ty),
        )
    }};

    // The instantiation values of an implementation's parameters.
    //
    // An `inline` implementation with a `where` clause (only `Cow` today) does
    // not resolve its parameters at all: its reference always reports the
    // declaration's own `Generic` placeholders. The two flags arrive in the
    // order `typed_generics, inline`.
    (@params false, true [$($generic:ident),*]) => {
        &[$($crate::__internal::BuiltinParam::Generic(
            stringify!($generic),
            ::std::any::type_name::<$generic>,
        )),*]
    };
    (@params $typed_generics:tt, $inline:tt [$($generic:ident),*]) => {
        &[$($crate::__internal::BuiltinParam::Resolved(
            stringify!($generic),
            ::std::any::type_name::<$generic>,
            <$generic as $crate::Type>::definition,
        )),*]
    };

    // The two datatype builders: the one used for inline expansion resolves the
    // concrete arguments, and the one filling the canonical `NamedDataType::ty`
    // of a named definition resolves them through placeholder types that shadow
    // the parameters of the generated `definition` (and so must be in their own
    // scope).
    //
    // Non-generic declarations (`[]`) call `<$as_ty as Type>::definition` directly
    // instead of monomorphising `Types::define::<$as_ty>`.
    (@builders $inline:tt, $container:tt [] $as_ty:ty) => {
        (<$as_ty as $crate::Type>::definition, <$as_ty as $crate::Type>::definition)
    };
    (@builders false, false [$($generic:ident),*] $as_ty:ty) => {
        // Both are the function item `Types::define::<..>` rather than a closure
        // around it: the method is monomorphised either way (it is what resolves the
        // datatype), and the function item adds no closure body or `call_once` shim
        // of its own.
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

macro_rules! _impl_passthrough {
    (
        $(
            $head:ident :: $( $tail:ident )::+ < $( $generic:ident ),+ >
            $( where { $($bounds:tt)* } )?
            = $kind:ident
        );+ $(;)?
    ) => {
        $(
            impl_passthrough!(@one $head :: $( $tail )::+ < $( $generic ),+ > $( where { $($bounds)* } )? = $kind);
        )+
    };
    (@one $head:ident :: $( $tail:ident )::+ < $( $generic:ident ),+ > where { $($bounds:tt)* } = $kind:ident) => {
        impl<$( $generic ),+> Type for $head :: $( $tail )::+ < $( $generic ),+ >
        where
            $($bounds)*
        {
            fn definition(types: &mut Types) -> DataType {
                impl_passthrough!(@body $head :: $( $tail )::+ < $( $generic ),+ >, $kind, types)
            }
        }
    };
    (@one $head:ident :: $( $tail:ident )::+ < $( $generic:ident ),+ > = $kind:ident) => {
        impl<$( $generic: Type ),+> Type for $head :: $( $tail )::+ < $( $generic ),+ > {
            fn definition(types: &mut Types) -> DataType {
                impl_passthrough!(@body $head :: $( $tail )::+ < $( $generic ),+ >, $kind, types)
            }
        }
    };
    (@body $head:ident :: $( $tail:ident )::+ < $( $generic:ident ),+ >, $kind:ident, $types:ident) => {{
        static __SPECTA_DECLARATION: $crate::types::BuiltinDeclaration =
            $crate::types::BuiltinDeclaration {
                id: $crate::__internal::Id::new("", stringify!($head::$( $tail )::+ < $( $generic ),+ >)),
                name: impl_ndt!(@type_name $head :: $( $tail )::+ < $( $generic ),+ >),
                module_path: impl_ndt!(@module_path $head :: $( $tail )::+),
                generics: &[
                    $(
                        $crate::datatype::GenericDefinition::new(
                            ::std::borrow::Cow::Borrowed(stringify!($generic)),
                            None,
                        ),
                    )+
                ],
                has_const_param: false,
                inline: false,
                passthrough: true,
            };

        $types.define_builtin(
            &__SPECTA_DECLARATION,
            &[$($crate::__internal::BuiltinParam::Resolved(
                stringify!($generic),
                ::std::any::type_name::<$generic>,
                <$generic as $crate::Type>::definition,
            )),+],
            impl_passthrough!(@kind $kind),
        )
    }};
    (@kind list) => { $crate::types::BuiltinBody::List { unique: false } };
    (@kind set) => { $crate::types::BuiltinBody::List { unique: true } };
    (@kind map) => { $crate::types::BuiltinBody::Map };
    (@kind wrapper) => { $crate::types::BuiltinBody::Wrapper };
}

#[allow(unused_imports)]
pub(crate) use _impl_ndt as impl_ndt;
#[allow(unused_imports)]
pub(crate) use _impl_passthrough as impl_passthrough;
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
