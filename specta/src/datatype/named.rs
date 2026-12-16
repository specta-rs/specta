use std::{
    any::TypeId,
    borrow::Cow,
    mem,
    panic::{self, AssertUnwindSafe, Location},
};

use crate::{
    Types,
    datatype::{
        Attributes, DataType, Generic, NamedReference, NamedReferenceType, RecursiveInlineFrame,
        RecursiveInlineType, Reference, generic::GenericDefinition, reference::NamedId,
    },
    types::Slot,
};

/// Resolves any named types created by `func` as inline references.
/// This is emitted when `#[specta(inline)]` is used on a field so the inner fields `Type` implementation knows to inline.
pub fn inline<R>(types: &mut Types, func: impl FnOnce(&mut Types) -> R) -> R {
    let prev = mem::replace(&mut types.should_inline, true);
    let result = panic::catch_unwind(AssertUnwindSafe(|| func(types)));
    types.should_inline = prev;
    match result {
        Ok(result) => result,
        Err(payload) => panic::resume_unwind(payload),
    }
}

/// Named datatype with its own export identity.
///
/// Exporters commonly render these as top-level declarations, such as
/// `export type MyType = ...` in TypeScript. Other datatypes refer back to a
/// named datatype through [`Reference::Named`].
///
/// # Invariants
///
/// A declaration's identity is the [`NamedReference`] returned when it is
/// registered and the key it is stored under in [`Types`]; it is not part of
/// this value. The human-readable `name` alone is not guaranteed to be
/// globally unique.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct NamedDataType {
    /// Exported type name.
    pub name: Cow<'static, str>,
    /// Documentation comments attached to the source type.
    pub docs: Cow<'static, str>,
    /// Deprecation metadata attached to the source type.
    pub deprecated: Option<Deprecated>,
    /// Rust module path where the source type was defined.
    pub module_path: Cow<'static, str>,
    /// Source location where this named datatype was created.
    pub location: Location<'static>,
    /// Generic parameters declared by this named datatype.
    pub generics: Cow<'static, [GenericDefinition]>,
    /// Metadata attached to the declaration itself rather than to its shape.
    ///
    /// Container attributes normally live on the [`Struct`](crate::datatype::Struct)
    /// or [`Enum`](crate::datatype::Enum) node. They are recorded here only when an
    /// override such as `#[specta(type = ...)]` replaced that node.
    ///
    /// The derive also writes `specta:type_override` here whenever the exported
    /// shape isn't the one the type's own (de)serialize impls use: for a
    /// `#[specta(type = ...)]` override, and for a `#[specta(transparent)]` that
    /// serde doesn't share on a struct other than a one-field tuple struct.
    pub attributes: Attributes,
    /// The generalised datatype of this specific named data type.
    /// This is what will be used for creating `export Type = ...;` statements.
    ///
    /// This will be `None` for types which are container inlined as they aren't exported.
    pub ty: Option<DataType>,
}

impl NamedDataType {
    /// Constructs a named datatype with no body.
    ///
    /// The value is only the declaration's contents. Register it with
    /// [`Types::declare`], which returns the [`NamedReference`] other datatypes
    /// use to refer to it.
    ///
    /// The module path and source location are taken from the caller.
    ///
    /// ```rust
    /// use specta::{
    ///     Types,
    ///     datatype::{Field, NamedDataType, Primitive, Struct},
    /// };
    ///
    /// let mut types = Types::default();
    ///
    /// let mut user = NamedDataType::new("User");
    /// user.ty = Some(
    ///     Struct::named()
    ///         .field("id", Field::new(Primitive::u32.into()))
    ///         .build(),
    /// );
    /// let user = types.declare(user);
    ///
    /// // A recursive type is declared first, then refers to itself.
    /// let node = types.declare(NamedDataType::new("Node"));
    /// let next = Field::new(node.reference(vec![]).into());
    /// types.get_mut(&node).expect("declared").ty =
    ///     Some(Struct::named().field("next", next).build());
    ///
    /// assert_eq!(types.get(&user).map(|ndt| ndt.name.as_ref()), Some("User"));
    /// ```
    #[track_caller]
    pub fn new(name: impl Into<Cow<'static, str>>) -> Self {
        let location = Location::caller();
        Self {
            name: name.into(),
            docs: Cow::Borrowed(""),
            deprecated: None,
            module_path: file_path_to_module_path(location.file())
                .map(Into::into)
                .unwrap_or(Cow::Borrowed("virtual")),
            location: location.to_owned(),
            generics: Cow::Borrowed(&[]),
            attributes: Attributes::default(),
            ty: None,
        }
    }

    /// Initializes a named type for `identity`.
    ///
    /// This is used by `#[derive(Type)]` and the built-in `Type` implementation macros and must be used carefully.
    ///
    /// <div class="warning">
    ///
    /// **WARNING:** Do not call this outside of `specta` as its signature and behavior may change in minor releases!!!!
    ///
    /// </div>
    ///
    /// The identity is either a marker unique to one `impl Type` or a shared key. Every
    /// registration of an identity returns a use-site [`Reference`] and registers the canonical
    /// [`NamedDataType`] at most once per version. A higher version replaces a lower one. During
    /// first registration, a [`Slot::Building`] placeholder is inserted into [`Types`] before
    /// `build_ndt` runs so recursive named lookups can observe that the type is already being
    /// resolved instead of re-entering `build_ndt` (which would stack overflow).
    ///
    /// The returned reference depends on the current inline context:
    ///
    /// - When not inlining, this returns [`NamedReferenceType::Reference`] with
    ///   `instantiation_generics` as the concrete generic arguments for this use site.
    /// - When inlining, this calls `build_ty` and returns [`NamedReferenceType::Inline`] containing
    ///   the resulting datatype. The inline shape always comes from the implementation that was
    ///   called, even if another version provides the declaration.
    /// - If inline expansion recursively reaches the same identity, generic arguments, and
    ///   supplemental generic identities, this returns [`NamedReferenceType::Recursive`] so
    ///   exporters can avoid infinite expansion.
    ///
    /// `has_const_param` only affects the temporary resolution context used while `build_ndt`
    /// builds the canonical named type. That context controls implementations such as fixed-size
    /// arrays, so they intentionally don't become part of the global type identity
    /// (We don't want one call-sites const generic in the shared datatype on the `NamedDataType`).
    ///
    /// `passthrough` is for wrapper/container types whose own definition is inline but whose inner
    /// type should only see the caller's inline context. When passthrough expansion recursively
    /// reaches the same wrapper, it clears `Types::should_inline` before calling `build_ty` so the
    /// inner named type can break the cycle with a reference.
    ///
    /// `build_ndt` fills metadata and, for exported named types, `NamedDataType::ty`. `build_ty`
    /// builds the datatype used by inline references. If `build_ndt` panics, this removes the
    /// placeholder entry and restores the previous resolution context before resuming the panic.
    ///
    /// `generic_substitution_base` is the position the caller's generic-substitution scope held
    /// before it resolved this type's generic arguments. Both `build_ndt` and `build_ty` re-resolve
    /// those arguments, so this rewinds the scope to that position first, keeping the two
    /// traversals in lockstep instead of letting one consume the other's slots.
    #[doc(hidden)]
    #[track_caller]
    #[allow(clippy::too_many_arguments)]
    pub fn init_with_sentinel(
        marker: TypeId,
        label: &'static str,
        key: Option<(&'static str, u32)>,
        instantiation_generics: &[(Generic, DataType)],
        instantiation_generic_identities: &[&'static str],
        has_const_param: bool,
        passthrough: bool,
        generic_substitution_base: usize,
        types: &mut Types,
        build_ndt: fn(&mut Types, &mut NamedDataType),
        build_ty: fn(&mut Types) -> DataType,
    ) -> Reference {
        let (id, version) = NamedId::declaration(marker, label, key);
        Self::init(
            id,
            version,
            instantiation_generics.to_vec(),
            instantiation_generic_identities,
            has_const_param,
            passthrough,
            generic_substitution_base,
            Location::caller().to_owned(),
            types,
            &build_ndt,
            &build_ty,
        )
    }

    /// The shared body of [`NamedDataType::init_with_sentinel`].
    ///
    /// `build_ndt` is a `&dyn Fn` rather than a `fn` pointer so
    /// [`Types::define_named`] can pass a closure that captures the metadata it
    /// was given. Taking it by reference (instead of `impl Fn`) keeps this
    /// function non-generic, so it is compiled once in this crate instead of
    /// once per distinct closure type in every crate that derives `Type`.
    ///
    /// `location` is passed in rather than read here because callers such as
    /// [`Types::define_instantiation_params`] run this from inside a closure,
    /// which `#[track_caller]` cannot see through.
    #[track_caller]
    pub(crate) fn init(
        id: NamedId,
        version: u32,
        instantiation_generics: Vec<(Generic, DataType)>,
        instantiation_generic_identities: &[&'static str],
        has_const_param: bool,
        passthrough: bool,
        generic_substitution_base: usize,
        location: Location<'static>,
        types: &mut Types,
        build_ndt: &dyn Fn(&mut Types, &mut NamedDataType),
        mut build_ty: &dyn Fn(&mut Types) -> DataType,
    ) -> Reference {
        types.set_generic_substitution_cursor(generic_substitution_base);
        let caller_inline = types.should_inline;
        let mut inline = caller_inline || passthrough;

        // Register the in-progress placeholder unless an equal or higher
        // version is already known. A higher version replaces even a completed
        // definition: references already point at the key, so they resolve to
        // whichever definition ends up in the slot.
        let build = match types.types.get(&id) {
            None => {
                types.types.insert(
                    id.clone(),
                    Slot::Building {
                        version,
                        fallback: None,
                    },
                );
                true
            }
            Some(existing) if version > existing.version() => {
                if existing.is_done() {
                    types.len -= 1;
                }
                // Keep the exact slot this build supersedes: a Done is
                // restored if this build panics, and a Building lets the
                // enclosing build continue and publish its own result.
                let fallback = Some(Box::new(existing.clone()));
                types
                    .types
                    .insert(id.clone(), Slot::Building { version, fallback });
                true
            }
            Some(_) => false,
        };

        if build {
            let mut ndt = NamedDataType {
                location,
                // `build_ndt` will just override all of this.
                generics: Cow::Borrowed(&[]),
                attributes: Default::default(),
                ty: None,
                name: Cow::Borrowed(""),
                docs: Cow::Borrowed(""),
                deprecated: None,
                module_path: Cow::Borrowed(""),
            };

            let prev_inline = mem::replace(&mut types.should_inline, false);
            let prev_has_const_params = mem::replace(&mut types.has_const_params, has_const_param);

            let result = panic::catch_unwind(AssertUnwindSafe(|| build_ndt(types, &mut ndt)));
            types.should_inline = prev_inline;
            types.has_const_params = prev_has_const_params;
            if let Err(payload) = result {
                // A nested build may have replaced this slot with its own, and
                // it owns that entry now. Otherwise restore the definition this
                // build superseded, so references handed out for it keep
                // resolving.
                if let Some(Slot::Building {
                    version: owner,
                    fallback,
                }) = types.types.get(&id)
                    && *owner == version
                {
                    match fallback.clone() {
                        Some(previous) => {
                            if previous.is_done() {
                                types.len += 1;
                            }
                            types.types.insert(id.clone(), *previous);
                        }
                        None => {
                            types.types.remove(&id);
                        }
                    }
                }
                panic::resume_unwind(payload);
            };
            // Patch legacy Tauri channels, but preserve explicit opaque definitions.
            let is_tauri_type = ndt.name == "TAURI_CHANNEL"
                && ndt.module_path.starts_with("tauri::")
                && !matches!(ndt.ty, Some(DataType::Reference(Reference::Opaque(_))));
            if is_tauri_type {
                ndt.ty = None;
                inline = true;
                build_ty = &|_| {
                    unreachable!("Specta `build_ty` shouldn't be callable with `tauri::Channel`")
                };
            }

            // A nested build of a higher version may have replaced this slot,
            // and `Types::extend` may have completed it, in which case this
            // result is superseded and dropped.
            if matches!(
                types.types.get(&id),
                Some(Slot::Building { version: owner, .. }) if *owner == version
            ) {
                types.types.insert(
                    id.clone(),
                    Slot::Done {
                        version,
                        ndt: Box::new(ndt),
                    },
                );
                types.len += 1;
            }

            // We patch the Tauri `Type` implementation.
            if is_tauri_type {
                return Reference::Named(NamedReference {
                    id,
                    inner: NamedReferenceType::Reference {
                        generics: instantiation_generics,
                    },
                });
            }
        }

        if inline {
            if let Some(cycle_start) = types.inline_cycle_start(
                &id,
                instantiation_generic_identities,
                &instantiation_generics,
            ) {
                // No enclosing build may record its use site as non-recursive:
                // a type in a mutual cycle is not non-recursive either.
                types.inline_cycles += 1;

                // For container inline types we wanna passthrough instead of rejecting on the container.
                if passthrough {
                    let prev_inline = mem::replace(&mut types.should_inline, false);
                    let result = panic::catch_unwind(AssertUnwindSafe(|| build_ty(types)));
                    types.should_inline = prev_inline;

                    match result {
                        Ok(DataType::Reference(reference)) => return reference,
                        Ok(_) => {}
                        Err(payload) => panic::resume_unwind(payload),
                    }
                }

                let mut cycle = types.stack[cycle_start..]
                    .iter()
                    .map(|frame| frame.describe(types))
                    .collect::<Vec<_>>();
                cycle.push(RecursiveInlineFrame::describe(
                    types,
                    &id,
                    &instantiation_generics,
                ));

                return Reference::Named(NamedReference {
                    id,
                    inner: NamedReferenceType::Recursive(RecursiveInlineType::from_cycle(
                        cycle,
                        instantiation_generics.to_vec(),
                    )),
                });
            }

            // Say for `Box<T>` if we put `#[specta(inline)]` on it we will,
            // naively inline the `Box` instead of `T`.
            //
            // "wrapper" types enable this to properly to passthrough inline to the inner type's resolution.
            let child_inline = passthrough && caller_inline;
            let prev_inline = (types.should_inline != child_inline)
                .then(|| mem::replace(&mut types.should_inline, child_inline));
            let cycles_before = types.inline_cycles;
            types.push_inline_frame(
                id.clone(),
                instantiation_generic_identities,
                Some(instantiation_generics),
            );
            let result = panic::catch_unwind(AssertUnwindSafe(|| build_ty(types)));
            if let Some(prev_inline) = prev_inline {
                types.should_inline = prev_inline;
            };
            types.pop_inline_frame();
            let result = match result {
                Ok(result) => result,
                Err(payload) => panic::resume_unwind(payload),
            };

            // Only an expansion that reached the end without reporting a cycle
            // proves its use site is non-recursive. A mutual cycle increments
            // the counter in the nested build, so the enclosing sites are not
            // recorded either.
            if types.inline_cycles == cycles_before {
                types.record_inline_expansion(
                    &id,
                    version,
                    instantiation_generic_identities,
                    child_inline,
                );
            }

            let dt = match result {
                DataType::Reference(reference) if passthrough && !caller_inline => {
                    return reference;
                }
                dt => Box::new(dt),
            };

            Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Inline { dt },
            })
        } else {
            Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Reference {
                    generics: instantiation_generics,
                },
            })
        }
    }
}

/// Runtime representation of Rust's `#[deprecated]` metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Deprecated {
    /// Optional deprecation note or replacement guidance.
    pub note: Option<Cow<'static, str>>,
    /// Optional version where the item became deprecated.
    pub since: Option<Cow<'static, str>>,
}

impl Deprecated {
    /// Constructs deprecation metadata without details.
    ///
    /// Corresponds to `#[deprecated]`.
    pub const fn new() -> Self {
        Self {
            note: None,
            since: None,
        }
    }

    /// Constructs deprecation metadata with a note.
    ///
    /// Corresponds to `#[deprecated = "Use something else"]`.
    ///
    /// `const` so a generated implementation can keep the metadata in a
    /// `static` and pass a reference to it, instead of building a temporary in
    /// every monomorphised `definition`.
    pub const fn with_note(note: Cow<'static, str>) -> Self {
        Self {
            note: Some(note),
            since: None,
        }
    }

    /// Constructs deprecation metadata with a note and optional `since` version.
    ///
    /// Corresponds to `#[deprecated(since = "1.0.0", note = "Use something else")]`.
    ///
    /// `const` for the same reason as [`Deprecated::with_note`].
    pub const fn with_since_note(
        since: Option<Cow<'static, str>>,
        note: Cow<'static, str>,
    ) -> Self {
        Self {
            note: Some(note),
            since,
        }
    }
}

/// The Rust path of a declaration, used in diagnostics and recursive-cycle
/// descriptions.
pub(crate) fn named_type_path(ndt: &NamedDataType) -> Cow<'static, str> {
    if ndt.module_path.is_empty() {
        ndt.name.clone()
    } else {
        Cow::Owned(format!("{}::{}", ndt.module_path, ndt.name))
    }
}

fn file_path_to_module_path(file_path: &str) -> Option<String> {
    // `str::replace` allocates whether or not it replaces anything, so the
    // separator normalisation only runs for a path that has a backslash. This
    // is called for every `NamedDataType::new`.
    let normalized = if file_path.contains('\\') {
        Cow::Owned(file_path.replace('\\', "/"))
    } else {
        Cow::Borrowed(file_path)
    };

    let (prefix, path) = if let Some(path) = normalized.strip_prefix("src/") {
        ("crate", path)
    } else {
        ("tests", normalized.strip_prefix("tests/")?)
    };

    let path = path.strip_suffix(".rs")?;
    // A crate root (`lib.rs`/`main.rs` directly in the source directory) or a
    // `mod.rs` file describes its parent module, not a child named after the file.
    // A nested `foo/lib.rs` is an ordinary module called `lib`.
    let path = match path {
        "lib" | "main" | "mod" => "",
        path => path.strip_suffix("/mod").unwrap_or(path),
    };

    // Join the segments in place rather than replacing the separators into one
    // String and formatting that into another.
    let mut out =
        String::with_capacity(prefix.len() + path.len() + 2 * path.matches('/').count() + 2);
    out.push_str(prefix);
    if !path.is_empty() {
        for segment in path.split('/') {
            out.push_str("::");
            out.push_str(segment);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::file_path_to_module_path;
    use crate::Types;
    use crate::datatype::DataType;
    use std::any::TypeId;

    #[test]
    fn duplicate_identity_reuses_the_first_definition() {
        fn first(_: &mut Types, ndt: &mut super::NamedDataType) {
            ndt.name = std::borrow::Cow::Borrowed("Dup");
            ndt.module_path = std::borrow::Cow::Borrowed("test");
        }

        fn duplicate(_: &mut Types, _: &mut super::NamedDataType) {
            panic!("a duplicate identity must not rebuild the definition");
        }

        fn inline(_: &mut Types) -> DataType {
            unreachable!("inline definitions are not built for a non-inline type")
        }

        let mut types = Types::default();
        super::NamedDataType::init_with_sentinel(
            TypeId::of::<()>(),
            "test::Dup",
            Some(("test::Dup", 0)),
            &[],
            &[],
            false,
            false,
            0,
            &mut types,
            first,
            inline,
        );
        // The second registration has the same identity but a different builder.
        // It must reuse the first definition instead of exporting another type
        // with the same name.
        super::NamedDataType::init_with_sentinel(
            TypeId::of::<()>(),
            "test::Dup",
            Some(("test::Dup", 0)),
            &[],
            &[],
            false,
            false,
            0,
            &mut types,
            duplicate,
            inline,
        );

        assert_eq!(types.named_len(), 1);
        let ndt = types
            .iter_sorted()
            .next()
            .expect("the definition is registered");
        assert_eq!(ndt.name, "Dup");
    }

    #[test]
    fn extending_during_resolution_counts_the_entry_once() {
        use std::cell::RefCell;

        thread_local! {
            static OTHER: RefCell<Types> = RefCell::new(Types::default());
        }

        const KEY: &str = "test::ExtendDuringResolution";

        fn metadata(ndt: &mut super::NamedDataType) {
            ndt.name = std::borrow::Cow::Borrowed("ExtendDuringResolution");
            ndt.module_path = std::borrow::Cow::Borrowed("test");
            ndt.ty = Some(crate::datatype::Primitive::str.into());
        }

        fn build(_: &mut Types, ndt: &mut super::NamedDataType) {
            metadata(ndt);
        }

        // A definition that merges another collection into the one being built,
        // as an exporter that has already collected this type would.
        fn build_while_extending(types: &mut Types, ndt: &mut super::NamedDataType) {
            metadata(ndt);
            OTHER.with(|other| types.extend(&other.borrow()));
        }

        fn inline(_: &mut Types) -> DataType {
            unreachable!("the definition is registered up front")
        }

        OTHER.with(|other| {
            super::NamedDataType::init_with_sentinel(
                TypeId::of::<()>(),
                KEY,
                Some((KEY, 0)),
                &[],
                &[],
                false,
                false,
                0,
                &mut other.borrow_mut(),
                build,
                inline,
            );
        });

        let mut types = Types::default();
        super::NamedDataType::init_with_sentinel(
            TypeId::of::<()>(),
            KEY,
            Some((KEY, 0)),
            &[],
            &[],
            false,
            false,
            0,
            &mut types,
            build_while_extending,
            inline,
        );

        // `Types::named_len` checks its count against the map, so a double count
        // shows up here rather than as a wrong length in an exporter.
        assert_eq!(types.named_len(), 1);
    }

    #[test]
    fn a_panicking_build_restores_the_best_extended_definition() {
        use std::cell::RefCell;

        thread_local! {
            static MID: RefCell<Types> = RefCell::new(Types::default());
        }

        fn u32_data_type(_: &mut Types) -> DataType {
            crate::datatype::Primitive::u32.into()
        }

        fn build_extend_then_panic(types: &mut Types, _: &mut super::NamedDataType) {
            MID.with(|mid| types.extend(&mid.borrow()));
            panic!("boom");
        }

        let key = "test::RestoreBest";

        let mut types = Types::default();
        types.define_named(
            TypeId::of::<()>(),
            key,
            Some((key, 1)),
            "V1",
            "test",
            "",
            None,
            None,
            u32_data_type,
        );

        let mut mid = Types::default();
        mid.define_named(
            TypeId::of::<()>(),
            key,
            Some((key, 2)),
            "V2",
            "test",
            "",
            None,
            None,
            u32_data_type,
        );
        MID.with(|slot| *slot.borrow_mut() = mid);

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            super::NamedDataType::init(
                super::NamedId::Key(key),
                3,
                Vec::new(),
                &[],
                false,
                false,
                0,
                std::panic::Location::caller().to_owned(),
                &mut types,
                &build_extend_then_panic,
                &u32_data_type,
            )
        }));
        assert!(result.is_err());

        // The version 2 definition imported during the failed build is a better
        // fallback than the version 1 definition the build replaced.
        let declaration = types.iter_sorted().next().expect("restored");
        assert_eq!(declaration.name, "V2");
        assert_eq!(types.named_len(), 1);
    }

    #[test]
    fn file_path_to_module_path_supports_unix_and_windows_separators() {
        assert_eq!(
            file_path_to_module_path("src/datatype/named.rs"),
            Some("crate::datatype::named".to_string())
        );
        assert_eq!(
            file_path_to_module_path("src\\datatype\\named.rs"),
            Some("crate::datatype::named".to_string())
        );
        assert_eq!(
            file_path_to_module_path("tests/tests/types.rs"),
            Some("tests::tests::types".to_string())
        );
        assert_eq!(
            file_path_to_module_path("tests\\tests\\types.rs"),
            Some("tests::tests::types".to_string())
        );
    }

    #[test]
    fn module_roots_map_to_their_parent_module() {
        assert_eq!(
            file_path_to_module_path("src/lib.rs"),
            Some("crate".to_string())
        );
        assert_eq!(
            file_path_to_module_path("src/main.rs"),
            Some("crate".to_string())
        );
        assert_eq!(
            file_path_to_module_path("src\\main.rs"),
            Some("crate".to_string())
        );
        assert_eq!(
            file_path_to_module_path("tests/lib.rs"),
            Some("tests".to_string())
        );
        assert_eq!(
            file_path_to_module_path("src/datatype/mod.rs"),
            Some("crate::datatype".to_string())
        );
        // Only a top-level `lib.rs` is a crate root; a nested one is a module.
        assert_eq!(
            file_path_to_module_path("src/foo/lib.rs"),
            Some("crate::foo::lib".to_string())
        );
    }
}
