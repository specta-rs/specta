use specta::{
    Types,
    datatype::{DataType, Fields, NamedReferenceType, Primitive, Reference},
};

/// Recursively replaces [`DataType`]s within a [`DataType`] structure from a set of remap rules.
///
/// `Remapper` is useful when a type should be represented differently for export
/// without changing the original Rust type or derive output. It performs [`DataType`]
/// equality checks while walking the [`DataType`] structure applying the transformations.
///
/// Rules are applied in the order they are registered. For each visited
/// [`DataType`], every matching rule is applied, with each rule seeing the
/// result of the previous matching rule.
///
/// <div class="warning">
///
/// **WARNING:** This is an advanced API!
///
/// It needs to be used carefully as it can easily break the safety of the end to end type contract.
///
/// You must ensure you have Serde applying the same transformations to the runtime data for it to be sound.
///
/// </div>
///
/// # Examples
///
/// Remap `u32` to `str` and `i32` to `bool`:
///
/// ```rust
/// use specta::{Types, datatype::{DataType, Field, List, NamedDataType, Primitive, Struct}};
/// use specta_util::Remapper;
///
/// let remapper = Remapper::new()
///     .rule(Primitive::u32.into(), Primitive::str.into())
///     .rule(Primitive::i32.into(), Primitive::bool.into());
///
/// // For a single `DataType`
/// assert_eq!(
///     remapper.remap_dt(DataType::List(List::new(Primitive::u32.into()))),
///     DataType::List(List::new(Primitive::str.into()))
/// );
///
/// // For a whole collection of types
/// # #[allow(unused)]
/// let types: Types = remapper.remap_types(Types::default());
/// ```
#[derive(Debug, Clone, Default)]
pub struct Remapper {
    rules: Vec<(DataType, DataType)>,
}

impl Remapper {
    /// Creates a remapper with no rules.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a rule that replaces exact matches of `from` with `to`.
    ///
    /// Rules are checked in the order they are registered. Replacements are
    /// recursively crawled, but a rule is not reapplied within the replacement
    /// subtree it created. This allows rules such as `T -> Vec<T>` to terminate.
    pub fn rule(mut self, from: DataType, to: DataType) -> Self {
        self.rules.push((from, to));
        self
    }

    /// Remaps the BigInt-style integer primitives — `i64`, `u64`, `i128`, `u128`,
    /// `isize` and `usize` — so they export as a plain `number` instead of
    /// erroring or exporting as `bigint`. Signed types map to `i32` and unsigned
    /// types to `u32` — a fixed-width integer, so the result is a clean `number`
    /// rather than the `number | null` that `f64` would produce.
    ///
    /// This is a convenience for the common case of calling [`rule`](Self::rule)
    /// once per integer type. `f128` is not included — it is not an integer;
    /// remap it by hand if you need to.
    ///
    /// <div class="warning">
    ///
    /// **This is a deliberately lossy escape hatch — hence `dangerous`.**
    ///
    /// A JavaScript `number` is an IEEE-754 double, so any integer larger than
    /// `Number.MAX_SAFE_INTEGER` (`2^53 - 1`) silently loses precision on the
    /// wire. A `u64` id or timestamp that grows past that range arrives on the
    /// frontend as the wrong value, with no error to warn you.
    ///
    /// Specta deliberately does not expose this as a global option. Calling this
    /// is you explicitly asserting — in the spirit of an `unsafe` block — that
    /// you accept that trade-off for these types, and only as a last resort.
    /// Prefer the per-field fixes in the
    /// [BigInt guidance](https://docs.rs/specta-typescript/latest/specta_typescript/struct.Error.html#bigint-forbidden):
    /// a narrower integer, a string on the wire, or `specta_typescript::Number`
    /// on a single field.
    ///
    /// As with any [`rule`](Self::rule), you must ensure Serde applies the same
    /// representation to the runtime data for the type contract to stay sound.
    ///
    /// </div>
    ///
    /// <div class="warning">
    ///
    /// **Remap for a TypeScript export, not for a schema export.**
    ///
    /// The narrowing is invisible in TypeScript, where `i32` and `i64` both
    /// render as `number`. Schema exporters have no BigInt guard to escape and
    /// model integer width natively, so they already export an `i64` correctly:
    /// `specta-jsonschema` and `specta-openapi` give it the full `i64`
    /// `minimum` and `maximum`. Remapping first narrows those to `i32`'s range,
    /// leaving a `"maximum"` of `2147483647` that real data violates — a
    /// millisecond timestamp is some 800× larger. The export still succeeds, so
    /// nothing warns you.
    ///
    /// [`remap_types`](Self::remap_types) returns a new collection rather than
    /// mutating in place, so remap a clone for TypeScript and export the
    /// original everywhere else.
    ///
    /// </div>
    ///
    /// # Examples
    ///
    /// ```rust
    /// use specta::Types;
    /// use specta_util::Remapper;
    ///
    /// let types = Types::default();
    /// let typescript_types = Remapper::new()
    ///     .dangerous_bigints_as_number()
    ///     .remap_types(types.clone());
    /// # let _ = (types, typescript_types);
    /// ```
    pub fn dangerous_bigints_as_number(mut self) -> Self {
        for signed in [Primitive::i64, Primitive::i128, Primitive::isize] {
            self = self.rule(
                DataType::Primitive(signed),
                DataType::Primitive(Primitive::i32),
            );
        }
        for unsigned in [Primitive::u64, Primitive::u128, Primitive::usize] {
            self = self.rule(
                DataType::Primitive(unsigned),
                DataType::Primitive(Primitive::u32),
            );
        }
        self
    }

    /// Applies the remap operation to a datatype, returning the remapped datatype.
    pub fn remap_dt(&self, mut dt: DataType) -> DataType {
        let active_rules = vec![false; self.rules.len()];
        self.remap_internal(&mut dt, &active_rules);
        dt
    }

    /// Applies the remap operation to every datatype in a [`Types`] collection, returning the remapped collection.
    pub fn remap_types(&self, types: Types) -> Types {
        types
            .map_roots(|mut dt| {
                let active_rules = vec![false; self.rules.len()];
                self.remap_internal(&mut dt, &active_rules);
                dt
            })
            .map(|mut ndt| {
                ndt.generics.to_mut().iter_mut().for_each(|generic| {
                    if let Some(dt) = &mut generic.default {
                        let active_rules = vec![false; self.rules.len()];
                        self.remap_internal(dt, &active_rules);
                    }
                });
                if let Some(dt) = &mut ndt.ty {
                    let active_rules = vec![false; self.rules.len()];
                    self.remap_internal(dt, &active_rules);
                }
                ndt
            })
    }

    fn remap_internal(&self, dt: &mut DataType, active_rules: &[bool]) {
        let mut active_rules = active_rules.to_vec();
        self.remap_rules(dt, &mut active_rules);

        match dt {
            DataType::Primitive(_) | DataType::Generic(_) => {}
            DataType::List(list) => self.remap_internal(&mut list.ty, &active_rules),
            DataType::Map(map) => {
                self.remap_internal(map.key_ty_mut(), &active_rules);
                self.remap_internal(map.value_ty_mut(), &active_rules);
            }
            DataType::Struct(s) => self.remap_fields(&mut s.fields, &active_rules),
            DataType::Enum(e) => {
                for (_, variant) in &mut e.variants {
                    self.remap_fields(&mut variant.fields, &active_rules);
                }
            }
            DataType::Tuple(tuple) => {
                for dt in &mut tuple.elements {
                    self.remap_internal(dt, &active_rules);
                }
            }
            DataType::Nullable(dt) => self.remap_internal(dt, &active_rules),
            DataType::Intersection(dts) => {
                for dt in dts {
                    self.remap_internal(dt, &active_rules);
                }
            }
            DataType::Reference(r) => self.remap_reference(r, &active_rules),
        }
    }

    fn remap_rules(&self, dt: &mut DataType, active_rules: &mut [bool]) {
        for (index, (from, to)) in self.rules.iter().enumerate() {
            if !active_rules[index] && *dt == *from {
                *dt = to.clone();
                active_rules[index] = true;
            }
        }
    }

    fn remap_fields(&self, fields: &mut Fields, active_rules: &[bool]) {
        match fields {
            Fields::Unit => {}
            Fields::Unnamed(fields) => {
                for field in &mut fields.fields {
                    if let Some(dt) = &mut field.ty {
                        self.remap_internal(dt, active_rules);
                    }
                }
            }
            Fields::Named(fields) => {
                for (_, field) in &mut fields.fields {
                    if let Some(dt) = &mut field.ty {
                        self.remap_internal(dt, active_rules);
                    }
                }
            }
        }
    }

    fn remap_reference(&self, reference: &mut Reference, active_rules: &[bool]) {
        let Reference::Named(reference) = reference else {
            return;
        };

        match &mut reference.inner {
            NamedReferenceType::Recursive(_) => {}
            NamedReferenceType::Inline { dt, .. } => self.remap_internal(dt, active_rules),
            NamedReferenceType::Reference { generics, .. } => {
                for (_, dt) in generics {
                    self.remap_internal(dt, active_rules);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use specta::{
        Types,
        datatype::{DataType, Field, List, NamedDataType, Primitive, Struct, Tuple},
    };

    use super::Remapper;

    #[test]
    fn remaps_multiple_rules_in_one_crawl() {
        let dt = DataType::Tuple(Tuple::new(vec![
            Primitive::u32.into(),
            Primitive::i32.into(),
        ]));

        let remapped = Remapper::new()
            .rule(Primitive::u32.into(), Primitive::str.into())
            .rule(Primitive::i32.into(), Primitive::bool.into())
            .remap_dt(dt);

        assert_eq!(
            remapped,
            DataType::Tuple(Tuple::new(vec![
                Primitive::str.into(),
                Primitive::bool.into()
            ]))
        );
    }

    #[test]
    fn rules_are_piped_in_registration_order() {
        let remapped = Remapper::new()
            .rule(Primitive::u32.into(), Primitive::i32.into())
            .rule(Primitive::i32.into(), Primitive::bool.into())
            .remap_dt(Primitive::u32.into());

        assert_eq!(remapped, Primitive::bool.into());
    }

    #[test]
    fn replacement_is_recrawled() {
        let remapped = Remapper::new()
            .rule(
                Primitive::u32.into(),
                DataType::List(List::new(Primitive::i32.into())),
            )
            .rule(Primitive::i32.into(), Primitive::bool.into())
            .remap_dt(Primitive::u32.into());

        assert_eq!(remapped, DataType::List(List::new(Primitive::bool.into())));
    }

    #[test]
    fn replacement_does_not_recrawl_the_rule_that_created_it() {
        let remapped = Remapper::new()
            .rule(
                Primitive::u32.into(),
                DataType::List(List::new(Primitive::u32.into())),
            )
            .remap_dt(Primitive::u32.into());

        assert_eq!(remapped, DataType::List(List::new(Primitive::u32.into())));
    }

    #[test]
    fn remaps_named_type_bodies() {
        let mut types = Types::default();
        {
            let mut ty = NamedDataType::new("User");
            ty.ty = Some(
                Struct::named()
                    .field("id", Field::new(Primitive::u32.into()))
                    .field("active", Field::new(Primitive::i32.into()))
                    .build(),
            );
            types.declare(ty)
        };

        let types = Remapper::new()
            .rule(Primitive::u32.into(), Primitive::str.into())
            .rule(Primitive::i32.into(), Primitive::bool.into())
            .remap_types(types);

        let debug = format!("{types:?}");
        assert!(debug.contains("Primitive(str)"));
        assert!(debug.contains("Primitive(bool)"));
    }

    #[test]
    fn dangerous_bigints_as_number_remaps_every_integer() {
        let remapper = Remapper::new().dangerous_bigints_as_number();

        for p in [Primitive::i64, Primitive::i128, Primitive::isize] {
            assert_eq!(
                remapper.remap_dt(DataType::Primitive(p.clone())),
                Primitive::i32.into(),
                "{p:?} should remap to i32",
            );
        }
        for p in [Primitive::u64, Primitive::u128, Primitive::usize] {
            assert_eq!(
                remapper.remap_dt(DataType::Primitive(p.clone())),
                Primitive::u32.into(),
                "{p:?} should remap to u32",
            );
        }

        // Safe-width integers and the (non-integer) f128 are left untouched.
        assert_eq!(
            remapper.remap_dt(Primitive::i32.into()),
            Primitive::i32.into()
        );
        assert_eq!(
            remapper.remap_dt(Primitive::u32.into()),
            Primitive::u32.into()
        );
        assert_eq!(
            remapper.remap_dt(Primitive::f128.into()),
            Primitive::f128.into()
        );
    }
}

#[cfg(test)]
mod root_tests {
    use specta::{
        Types,
        datatype::{DataType, Primitive},
    };

    use super::Remapper;

    #[test]
    fn remaps_registered_roots() {
        let types = Types::default().register::<u32>();
        let remapped = Remapper::new()
            .rule(Primitive::u32.into(), Primitive::str.into())
            .remap_types(types);

        assert_eq!(
            remapped.roots().cloned().collect::<Vec<_>>(),
            vec![DataType::Primitive(Primitive::str)]
        );
    }
}
