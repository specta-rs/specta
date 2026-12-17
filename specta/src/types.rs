use std::{
    any::TypeId,
    borrow::Cow,
    collections::hash_map,
    fmt, mem,
    ops::{Deref, DerefMut, Range},
    panic::{self, AssertUnwindSafe, Location},
    sync::OnceLock,
};

use crate::{
    Format, FormatError, Type,
    datatype::{
        self, DataType, Deprecated, Fields, Generic, GenericDefinition, NamedDataType, NamedId,
        NamedReference, NamedReferenceType, RecursiveInlineFrame, Reference,
    },
    hash::{FastHashMap, FastHashSet},
};

/// One entry in [`Types`].
///
/// A `Building` entry is a placeholder for a declaration whose body is being
/// resolved, so recursion can refer to it instead of re-entering resolution.
#[derive(Clone, Debug)]
pub(crate) enum Slot {
    /// The declaration is being built at this version.
    Building {
        version: u32,
        /// The slot this build superseded, restored if the build panics. It
        /// may be another placeholder, which lets an enclosing build continue.
        /// It is not counted in [`Types::named_len`].
        fallback: Option<Box<Slot>>,
    },
    /// The declaration is complete at this version.
    Done {
        version: u32,
        ndt: Box<NamedDataType>,
    },
}

impl Slot {
    pub(crate) fn version(&self) -> u32 {
        match self {
            Self::Building { version, .. } | Self::Done { version, .. } => *version,
        }
    }

    pub(crate) fn ndt(&self) -> Option<&NamedDataType> {
        match self {
            Self::Done { ndt, .. } => Some(ndt.as_ref()),
            Self::Building { .. } => None,
        }
    }

    pub(crate) fn ndt_mut(&mut self) -> Option<&mut NamedDataType> {
        match self {
            Self::Done { ndt, .. } => Some(ndt.as_mut()),
            Self::Building { .. } => None,
        }
    }

    pub(crate) fn is_done(&self) -> bool {
        matches!(self, Self::Done { .. })
    }

    /// Offers `done` as the definition to restore if this build (or an
    /// enclosing one) panics.
    ///
    /// The fallback chain mirrors the builds that were superseded. A completed
    /// definition replaces the first building slot whose version it reaches, and
    /// otherwise settles at the deepest point that keeps every newer build ahead
    /// of it.
    pub(crate) fn offer_fallback(&mut self, done: &Slot) {
        let Self::Building { version, fallback } = self else {
            return;
        };
        if done.version() >= *version {
            return;
        }

        match fallback.as_deref_mut() {
            None => *fallback = Some(Box::new(done.clone())),
            Some(Self::Done {
                version: current, ..
            }) => {
                if done.version() > *current {
                    *fallback = Some(Box::new(done.clone()));
                }
            }
            Some(existing @ Self::Building { .. }) => {
                if done.version() >= existing.version() {
                    *fallback = Some(Box::new(done.clone()));
                } else {
                    existing.offer_fallback(done);
                }
            }
        }
    }
}

/// The entries of [`Types`], with an index of where their bodies live.
///
/// The index answers [`Types::is_declaration_body`]. It is built on first use
/// and dropped by any mutable access to the entries, because only a mutation
/// can add, move or remove a body, so a stale index is never observed.
#[derive(Default)]
pub(crate) struct Slots {
    map: FastHashMap<NamedId, Slot>,
    /// Addresses of the completed bodies, shifted right by three bits because
    /// the low bits of an aligned address carry no information for the hasher.
    bodies: OnceLock<FastHashSet<usize>>,
}

impl Slots {
    fn body_key(dt: &DataType) -> usize {
        std::ptr::from_ref(dt).addr() >> 3
    }

    fn bodies(&self) -> &FastHashSet<usize> {
        self.bodies.get_or_init(|| {
            self.map
                .values()
                .filter_map(|slot| slot.ndt()?.ty.as_ref())
                .map(Self::body_key)
                .collect()
        })
    }
}

impl Deref for Slots {
    type Target = FastHashMap<NamedId, Slot>;

    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl DerefMut for Slots {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.bodies.take();
        &mut self.map
    }
}

impl Clone for Slots {
    fn clone(&self) -> Self {
        // The clone's bodies live at new addresses, so the index is not copied.
        Self {
            map: self.map.clone(),
            bodies: OnceLock::new(),
        }
    }
}

impl fmt::Debug for Slots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.map.fmt(f)
    }
}

/// Collection of named datatypes that can be exported together.
///
/// Resolving a [`Type`] adds every named type it depends on to this collection.
/// Exporters usually receive a completed `Types` value and iterate over the
/// collected [`NamedDataType`] entries.
///
/// # Invariants
///
/// Internally, entries may temporarily be placeholders while recursive types are
/// resolving. Public iterators and [`Types::named_len`] expose only completed
/// [`NamedDataType`] values.
#[derive(Default, Clone)]
pub struct Types {
    /// Concrete datatypes returned by explicit top-level registrations.
    roots: Vec<DataType>,

    /// Registered named datatypes keyed by their stable identity.
    ///
    /// A [`Slot::Building`] value is a placeholder for a datatype whose
    /// definition is currently being resolved. This lets recursive definitions
    /// refer to the in-progress type without re-entering resolution
    /// indefinitely.
    pub(crate) types: Slots,

    /// Cached count of [`Slot::Done`] entries in [`Self::types`].
    ///
    /// Placeholders are excluded. Keeping this count avoids repeatedly walking
    /// the full map when exporters ask for iterator lengths which we need for `ExactSizeIterator`.
    pub(crate) len: usize,

    /// Stack of inline named-type expansions currently being resolved.
    ///
    /// Each entry is a hash of the named type identity and concrete generic
    /// arguments for that inline use site. Seeing the same entry twice means an
    /// inline definition has recursively reached itself, so resolution can emit
    /// a recursive reference instead of expanding forever.
    pub(crate) stack: Vec<InlineResolutionFrame>,

    /// Generic-argument identities of the frames in [`Self::stack`].
    ///
    /// All frames share this buffer so that a frame push does not need an
    /// allocation of its own. Each frame records the range that belongs to it.
    stack_identities: Vec<&'static str>,

    /// Whether named types discovered in the current context should be inlined.
    ///
    /// This is set while resolving fields annotated with `#[specta(inline)]` and
    /// similar container/wrapper contexts. It is temporarily cleared when
    /// building canonical named definitions so top-level registrations are not
    /// accidentally affected by a use-site inline request.
    pub(crate) should_inline: bool,

    /// Whether the current named-type definition is being built with const parameters.
    ///
    /// This remains `false` unless Specta is exporting the canonical definition
    /// for a `#[derive(Type)]` type that declares one or more const-generic
    /// parameters.
    ///
    /// Consider a type like this:
    ///
    /// ```rs
    /// #[derive(Type)]
    /// struct Demo<const N: usize> {
    ///     data: [u32; N],
    /// }
    /// ```
    ///
    /// If `impl Type for [T; N]` always exported the concrete array length, the
    /// first encountered value of `N` would be baked into the shared global
    /// definition for `Demo`, which is wrong. For example:
    ///
    /// ```rs
    /// pub struct A {
    ///     a: Demo<1>,
    ///     b: Demo<2>,
    /// }
    /// // becomes:
    /// // export type A = { a: Demo, b: Demo }
    /// // export type Demo = { [number] }; // This is invalid for the `b` field.
    ///
    /// // and if we encounter the fields in the opposite order it changes:
    ///
    /// pub struct B {
    ///     // we flipped field definition
    ///     b: Demo<2>,
    ///     a: Demo<1>,
    /// }
    /// // becomes:
    /// // export type A = { a: Demo, b: Demo }
    /// // export type Demo = { [number, number] }; // This is invalid for the `a` field.
    /// ```
    ///
    /// For a length to differ across two instantiations of the same type, the
    /// type must either have a const parameter or have a generic parameter whose
    /// type uses a trait associated constant.
    ///
    /// Specta does not support the trait-associated-constant case here because
    /// generic `T` parameters are shadowed by virtual structs that return generic
    /// references instead of flat datatypes.
    ///
    /// Therefore, including the fixed array length is safe as long as the
    /// current resolving context has no const parameters. This is tracked at
    /// runtime, avoiding brittle scans of the user's `TokenStream` in the derive
    /// macro.
    ///
    /// `specta_util::FixedArray<N, T>` can be used to force Specta to export a
    /// fixed-length array instead of a generic `number[]` when the user knows
    /// the length is safe to include. This does not fix the core issue, but it
    /// gives the user a way to assert the specific use site is correct.
    pub(crate) has_const_params: bool,

    /// Inline use sites whose expansion completed without recursion.
    ///
    /// Keyed by declaration identity, then by the concrete generic-argument
    /// identities and the inline context of the use site. A recorded site can
    /// skip rebuilding its generic arguments and resolution frame on a repeat:
    /// it cannot recurse, because the expansion that recorded it reached the
    /// end without reporting a cycle. A recursive use site is never recorded
    /// and always takes the full path, so cycle detection and its diagnostic
    /// frames stay exactly as they were.
    pub(crate) inline_expansions: FastHashMap<NamedId, Vec<InlineExpansion>>,

    /// Number of recursive inline expansions reported so far.
    ///
    /// A build compares this before and after its expansion; a change means a
    /// cycle was reported somewhere inside it, so the build must not record its
    /// use site as non-recursive (an enclosing type in a mutual cycle is not
    /// non-recursive either).
    pub(crate) inline_cycles: usize,

    /// Active generic-parameter substitutions, innermost scope last.
    ///
    /// While `#[derive(Type)]` builds the canonical declaration for a generic
    /// type it records each parameter here so that resolving the parameter's
    /// concrete type through [`Types::define`] yields a `Generic` placeholder
    /// instead. This lets the declaration be built from the *concrete* generic
    /// arguments (which satisfies any user trait bounds a field's own type
    /// declaration requires) without baking those arguments in.
    pub(crate) generic_substitutions: Vec<GenericSubstitution>,
}

/// One active generic-substitution scope.
///
/// `slots` holds one entry per type argument of the field type being resolved,
/// in source order, and `cursor` is the next slot [`Types::define_param`] will
/// consume. Ordering by *position* (rather than by `type_name`) is what fixes
/// <https://github.com/specta-rs/specta/issues/609>: a concrete type that
/// appears twice cannot say which parameter it came from, but the nested type
/// resolves its arguments in the same order they appear in the field type.
#[derive(Clone)]
pub(crate) struct GenericSubstitution {
    pub(crate) slots: Vec<GenericSubstitutionSlot>,
    /// Which slots have been taken, so a slot can be taken by name out of
    /// order (a type alias may reorder or fix arguments) without being handed
    /// out twice. Rewinding the cursor clears it from there onwards.
    pub(crate) consumed: Vec<bool>,
    pub(crate) cursor: usize,
}

impl GenericSubstitution {
    /// Takes the slot at the cursor, advancing past it.
    fn skip_consumed(&mut self) {
        while self
            .consumed
            .get(self.cursor)
            .is_some_and(|consumed| *consumed)
        {
            self.cursor += 1;
        }
    }

    /// Takes the first unconsumed slot at or after the cursor.
    fn take_slot(&mut self) -> Option<GenericSubstitutionSlot> {
        self.skip_consumed();
        let slot = self.slots.get(self.cursor)?.clone();
        self.consumed[self.cursor] = true;
        self.cursor += 1;
        Some(slot)
    }

    /// Takes a specific unconsumed slot.
    fn take_index(&mut self, index: usize) -> Option<GenericSubstitutionSlot> {
        if self.consumed.get(index).copied().unwrap_or(true) {
            return None;
        }

        self.consumed[index] = true;
        if index >= self.cursor {
            self.cursor = index + 1;
        }
        self.slots.get(index).cloned()
    }
}

/// One type-argument slot of a generic-substitution scope.
///
/// The derive builds these from the field type's argument list: a bare
/// enclosing parameter becomes [`GenericSubstitutionSlot::Generic`], a compound
/// argument that mentions enclosing parameters becomes
/// [`GenericSubstitutionSlot::Nested`], and anything else is
/// [`GenericSubstitutionSlot::Skip`].
#[doc(hidden)]
#[derive(Clone)]
pub enum GenericSubstitutionSlot {
    /// The argument is an enclosing parameter's concrete type; rewrite it.
    Generic {
        /// [`std::any::type_name`] of the enclosing parameter's concrete type.
        name: &'static str,
        /// The `Generic` to rewrite the argument to.
        generic: Generic,
    },
    /// The argument is a compound type; resolve it with these nested slots.
    Nested(Vec<GenericSubstitutionSlot>),
    /// The argument mentions no enclosing parameter.
    Skip,
}

impl GenericSubstitutionSlot {
    /// The concrete type name this slot rewrites, if any.
    fn name(&self) -> Option<&'static str> {
        match self {
            Self::Generic { name, .. } => Some(name),
            _ => None,
        }
    }
}

/// One inline use site that expanded without recursion.
#[derive(Debug, Clone)]
pub(crate) struct InlineExpansion {
    /// The implementation version that produced the expansion.
    ///
    /// Keyed declarations can replace one implementation with another, and two
    /// versions may differ in recursion. A record only describes the
    /// implementation whose build function ran, so a repeat of a different
    /// version must not reuse it.
    version: u32,
    /// The concrete generic-argument identities of the use site.
    identities: Box<[&'static str]>,
    /// Whether the expansion inlined the named types it reached.
    ///
    /// A passthrough container resolves its children differently depending on
    /// the caller's inline request, so a non-recursive expansion in one context
    /// does not prove the other context is non-recursive.
    inlined_children: bool,
}

/// One entry on the inline resolution stack.
///
/// Only the identity of the use site is stored. The human-readable description
/// (module path, type name, rendered generic arguments) is built on demand when
/// a cycle is reported, because frames are pushed for every inline and
/// passthrough use site while cycles are rare.
#[derive(Debug, Clone)]
pub(crate) struct InlineResolutionFrame {
    pub(crate) id: NamedId,
    /// Range of this frame's generic-argument identities in
    /// [`Types::stack_identities`].
    ///
    /// Kept as a range rather than a `Vec` so pushing a frame does not need its
    /// own allocation: frames are pushed and popped for every inline use site
    /// and the arguments are tiny.
    identities: Range<usize>,
    /// The concrete generic arguments of this use site.
    ///
    /// Owned because an inlined generic type records its arguments as
    /// placeholders, so two different instantiations can carry identical
    /// [`DataType`] arguments and both have to be compared. The caller
    /// already owns this vector when it enters the frame, so moving it in
    /// avoids cloning the (potentially deep) datatypes.
    ///
    /// `None` marks a use site already known not to recurse. Such a frame is
    /// only a safety net: if the site unexpectedly reaches itself, the identity
    /// match still ends the expansion instead of overflowing the stack.
    generics: Option<Vec<(Generic, DataType)>>,
}

impl InlineResolutionFrame {
    /// Whether this frame is the same use site as `id` with `generics`.
    ///
    /// This replaces the previous hashed comparison: comparing the identity and
    /// arguments directly is both cheaper (no hashing of whole `DataType`
    /// trees) and free of hash collisions, which could previously report a
    /// cycle that did not exist.
    pub(crate) fn is_use_site(
        &self,
        types: &Types,
        id: &NamedId,
        generic_identities: &[&'static str],
        generics: &[(Generic, DataType)],
    ) -> bool {
        // Cheapest comparisons first; the datatypes are the expensive part.
        self.id == *id
            && types.stack_identities[self.identities.clone()] == *generic_identities
            && match &self.generics {
                Some(known) => known == generics,
                // The identities already distinguish every instantiation, so a
                // frame that did not record its datatypes still matches.
                None => true,
            }
    }

    /// Renders this frame's description for a reported cycle.
    pub(crate) fn describe(&self, types: &Types) -> RecursiveInlineFrame {
        RecursiveInlineFrame::describe(
            types,
            &self.id,
            self.generics.as_deref().unwrap_or_default(),
        )
    }
}

/// One type parameter of a generic `Type` implementation, in declaration order.
///
/// A derived `definition` builds an array of these and hands it to
/// [`Types::define_instantiation_params`], which resolves each parameter through
/// the active generic substitution and builds the instantiation metadata. That
/// keeps the per-instantiation scaffolding compiled once in this crate instead
/// of once per monomorphised `definition`.
#[doc(hidden)]
pub enum InstantiationParam {
    /// A parameter this implementation resolves.
    Resolved {
        /// The parameter's name, as written.
        name: &'static str,
        /// [`std::any::type_name`] of the concrete argument.
        ///
        /// Resolution matches a substitution slot by concrete type when exactly
        /// one slot names it, which is what keeps a type alias that reorders or
        /// fixes its arguments aligned (see [`Types::define_param`]).
        identity: &'static str,
        /// `<T as Type>::definition`.
        definition: fn(&mut Types) -> DataType,
    },
    /// A parameter this implementation never resolves: it is always reported as
    /// its own `Generic` placeholder.
    ///
    /// The built-in `impl_ndt!` containers use this for an inline definition
    /// whose `where` clause keeps the parameter opaque, so its reference carries
    /// the declaration's `Generic` rather than the concrete argument.
    Generic {
        /// The parameter's name, as written.
        name: &'static str,
    },
    /// A parameter this implementation does not resolve. Its substitution slot
    /// is stepped over so the parameters after it stay aligned (see issue
    /// <https://github.com/specta-rs/specta/issues/609>).
    Skipped,
}

/// The constants of one built-in `impl_ndt!` implementation, passed to
/// [`Types::define_builtin`].
pub(crate) struct BuiltinDeclaration {
    /// Process-unique static marker identifying this built-in declaration (carrying its diagnostic label).
    pub(crate) id: crate::__internal::Id,
    pub(crate) name: &'static str,
    pub(crate) module_path: &'static str,
    pub(crate) generics: &'static [GenericDefinition],
    pub(crate) has_const_param: bool,
    pub(crate) inline: bool,
    pub(crate) passthrough: bool,
}

/// How a built-in container constructs its datatype.
#[derive(Copy, Clone)]
pub(crate) enum BuiltinBody {
    /// Explicit `(build_ty, build_reference_ty)` function pointers.
    Custom(fn(&mut Types) -> DataType, fn(&mut Types) -> DataType),
    /// Passthrough list (`Vec<T>`, `VecDeque<T>`, `HashSet<T>`, ...) built from `params[0]`.
    List { unique: bool },
    /// Passthrough map (`HashMap<K, V>`, `BTreeMap<K, V>`) built from `params[0]` and `params[1]`.
    Map,
    /// Passthrough transparent wrapper (`Box<T>`, `Rc<T>`, `Arc<T>`, ...) built from `params[0]`.
    Wrapper,
}

/// Writes the declaration-level [`Attributes`] of a named datatype.
///
/// Generated code passes a `fn` item, so a declaration records attributes of
/// any value type without a closure being compiled per instantiation. It runs
/// once, when the declaration is first built.
pub(crate) type BuildAttributes = fn(&mut Types, &mut datatype::Attributes);

/// Everything one instantiation of a named datatype fixes, gathered so
/// [`Types::instantiate`] can build it without being generic.
struct Instantiation<'a> {
    id: NamedId,
    version: u32,
    name: &'static str,
    module_path: &'static str,
    generics: Cow<'static, [GenericDefinition]>,
    docs: &'static str,
    /// Borrowed rather than owned so a `static` path can pass a reference to
    /// its metadata: an owned `Option<Deprecated>` is a temporary that every
    /// monomorphised `definition` would need a drop flag, drop glue and a
    /// cleanup path for.
    deprecated: Option<&'a Deprecated>,
    /// Writes declaration-level metadata, such as the container attributes of
    /// a type whose shape `#[specta(type = ..)]` replaced.
    build_attributes: Option<BuildAttributes>,
    instantiation_generics: Vec<(Generic, DataType)>,
    instantiation_generic_identities: &'a [&'static str],
    has_const_param: bool,
    inline: bool,
    passthrough: bool,
    generic_substitution_base: usize,
    generic_substitution_after: usize,
    location: Location<'static>,
    build_ty: &'a dyn Fn(&mut Types) -> DataType,
    build_reference_ty: &'a dyn Fn(&mut Types) -> DataType,
}

impl fmt::Debug for Types {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Types")
            .field("types", &self.types)
            .field("roots", &self.roots)
            .finish()
    }
}

impl Types {
    /// Registers `T` and its named dependencies with the collection.
    ///
    /// This consumes and returns `self`, making it convenient to chain multiple
    /// registrations.
    pub fn register<T: Type + ?Sized>(mut self) -> Self {
        self.register_with(T::definition);
        self
    }

    /// Registers `T` and its named dependencies with the collection in-place.
    pub fn register_mut<T: Type + ?Sized>(&mut self) -> &mut Self {
        self.register_with(T::definition)
    }

    /// The non-generic body of [`Types::register`] and [`Types::register_mut`],
    /// so each registered type only compiles a call with its `definition`.
    fn register_with(&mut self, definition: fn(&mut Types) -> DataType) -> &mut Self {
        let root = definition(self);
        self.roots.push(root);
        self
    }

    /// Resolves `T` like [`Type::definition`], honouring any active generic
    /// substitution.
    ///
    /// Call this from a hand-written generic [`Type`](crate::Type) implementation
    /// instead of `<T as Type>::definition(types)`. When the caller is building a
    /// type's canonical *declaration*, an active scope maps the argument to a
    /// [`Generic`] node rather than one concrete definition; otherwise this
    /// simply calls `T`'s definition. A compound argument that mentions
    /// enclosing parameters resolves through the nested scope the caller paired
    /// with its slot, so a field type keeps its generic parameters instead of
    /// baking in the first instantiation.
    ///
    /// Generated implementations resolve *positionally* with
    /// [`Types::define_param`] instead, because their parameters are known at
    /// expansion time and two of them may share a concrete type. This method
    /// looks `T` up by [`std::any::type_name`] in the **innermost** scope only —
    /// it must not fall through to an enclosing one, or the argument would leak
    /// into a nested declaration.
    ///
    /// # Contract
    ///
    /// Resolve each argument **once**, in declaration order: the scope hands out
    /// its slots positionally, so a skipped or reordered argument misaligns
    /// every later one. That produces a silently wrong export rather than a
    /// compile error.
    ///
    /// # Example
    ///
    /// ```
    /// use specta::{datatype::DataType, Type, Types};
    ///
    /// # #[allow(dead_code)]
    /// struct Wrapper<T>(T);
    ///
    /// impl<T: Type> Type for Wrapper<T> {
    ///     fn definition(types: &mut Types) -> DataType {
    ///         // Not `<T as Type>::definition(types)`: resolving through
    ///         // `define` records `T` as a generic parameter of the
    ///         // declaration instead of one concrete argument.
    ///         types.define::<T>()
    ///     }
    /// }
    ///
    /// let mut types = Types::default();
    /// let _: DataType = <Wrapper<u8> as Type>::definition(&mut types);
    /// ```
    pub fn define<T: Type + ?Sized>(&mut self) -> DataType {
        self.define_with(std::any::type_name::<T>(), T::definition)
    }

    /// The non-generic body of [`Types::define`].
    ///
    /// Keeping it out of the generic method means a crate with many
    /// instantiations compiles this logic once instead of once per `T`: each
    /// `define::<T>` call site is only `type_name` plus one indirect call.
    pub(crate) fn define_with(
        &mut self,
        name: &'static str,
        f: fn(&mut Types) -> DataType,
    ) -> DataType {
        if let Some(generic) = self.take_substitution(name) {
            return DataType::Generic(generic);
        }

        if let Some(slots) = self.take_nested_slot() {
            return self.with_generic_substitution_fn(&slots, f);
        }

        f(self)
    }

    /// Resolves the field type itself, like [`Types::define`].
    ///
    /// Unlike [`Types::define`], this never consumes a
    /// [`GenericSubstitutionSlot::Nested`] slot: the scope's slots describe the
    /// field type's *arguments*, and a compound argument belongs to the field
    /// type's own resolution rather than to the field type. It only rewrites a
    /// bare-parameter field (`struct A<T> { a: T }`), consuming that parameter's
    /// slot.
    #[doc(hidden)]
    pub fn define_root<T: Type + ?Sized>(&mut self) -> DataType {
        self.define_root_with(std::any::type_name::<T>(), T::definition)
    }

    /// The non-generic body of [`Types::define_root`].
    pub(crate) fn define_root_with(
        &mut self,
        name: &'static str,
        f: fn(&mut Types) -> DataType,
    ) -> DataType {
        match self.take_substitution(name) {
            Some(generic) => DataType::Generic(generic),
            None => f(self),
        }
    }

    /// Registers a named datatype that declares no generic parameters.
    ///
    /// This is [`NamedDataType::init_with_sentinel`] with every argument that
    /// the `#[derive(Type)]` output would fix up front: no instantiation
    /// generics or identities, no const parameters and no passthrough, with the
    /// caller's cursor as the substitution base. The build function both fills
    /// `NamedDataType::ty` and serves as the inline definition.
    ///
    /// It exists so the derive — for which this is the common case — emits one
    /// call instead of the full argument list plus a closure that only assigns
    /// the metadata it was given. It is `#[track_caller]` so the recorded
    /// [`NamedDataType::location`] stays the derive's own.
    ///
    /// `build_ty` runs inside one empty generic-substitution scope, which keeps
    /// the fields of a non-generic container from seeing an enclosing
    /// declaration's scope (issue #609). Doing it here means the derive does not
    /// emit a fresh `with_generic_substitution(&[], ..)` closure — and so a
    /// second copy of the whole body — for every type it derives.
    #[doc(hidden)]
    #[track_caller]
    pub fn define_named(
        &mut self,
        marker: TypeId,
        label: &'static str,
        key: Option<(&'static str, u32)>,
        name: &'static str,
        module_path: &'static str,
        docs: &'static str,
        deprecated: Option<Deprecated>,
        build_attributes: Option<BuildAttributes>,
        build_ty: fn(&mut Types) -> DataType,
    ) -> DataType {
        let (id, version) = NamedId::declaration(marker, label, key);

        // A type with no generic parameters and no inline request produces the
        // same empty reference every time. Once its declaration is complete,
        // skip the per-call scaffolding: there is no metadata to build, no
        // substitution scope to hide, and no body to resolve.
        if !self.should_inline && self.is_completed(&id, version) {
            return Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Reference {
                    generics: Vec::new(),
                },
            })
            .into();
        }

        let generic_substitution_base = self.generic_substitution_cursor();
        let location = Location::caller().to_owned();

        self.with_generic_substitution(&[], |types| {
            NamedDataType::init(
                id,
                version,
                Vec::new(),
                &[],
                false,
                false,
                generic_substitution_base,
                location,
                types,
                &|types, ndt| {
                    ndt.name = Cow::Borrowed(name);
                    ndt.module_path = Cow::Borrowed(module_path);
                    ndt.docs = Cow::Borrowed(docs);
                    ndt.deprecated = deprecated.clone();
                    if let Some(build_attributes) = build_attributes {
                        build_attributes(types, &mut ndt.attributes);
                    }
                    ndt.ty = Some(build_ty(types));
                },
                &build_ty,
            )
            .into()
        })
    }

    /// Registers a named datatype with the arguments a generic `Type`
    /// implementation fixes per instantiation.
    ///
    /// This is the non-generic half of [`NamedDataType::init_with_sentinel`]:
    /// the derived code and the built-in container implementations in this
    /// crate pass everything that only depends on the concrete instantiation —
    /// the name, module path, generic declarations and the two datatype builders
    /// — as arguments, and both the metadata builder and the inline wrapping are
    /// compiled once in this crate. Previously each concrete `Vec<X>`,
    /// `Option<X>`, ... instantiation compiled its own copy of those closure
    /// bodies.
    ///
    /// `generics` and `deprecated` are borrowed, so a `definition` body passes
    /// promoted constants and a reference to a `static` instead of building a
    /// `Cow` and an `Option<Deprecated>` temporary. Those are the difference
    /// between the body being the parameter table plus one call and it also
    /// carrying two drop flags, two drop-glue calls and a cleanup path — once
    /// per monomorphisation.
    ///
    /// `params` holds one entry per type parameter of the implementation, in
    /// declaration order. This resolves them exactly like the generated code
    /// used to — [`Types::define_param`] for a parameter the implementation
    /// resolves, [`Types::skip_param_slot`] for one it does not — and reads the
    /// substitution cursor around them itself.
    ///
    /// The point is code size: a crate with many instantiations otherwise
    /// compiles the array construction and drop glue of every `definition` body
    /// once per concrete argument.
    #[doc(hidden)]
    #[track_caller]
    #[allow(clippy::too_many_arguments)]
    pub fn define_instantiation_params(
        &mut self,
        marker: TypeId,
        label: &'static str,
        key: Option<(&'static str, u32)>,
        name: &'static str,
        module_path: &'static str,
        generics: &'static [GenericDefinition],
        docs: &'static str,
        deprecated: Option<&'static Deprecated>,
        build_attributes: Option<BuildAttributes>,
        params: &[InstantiationParam],
        instantiation_generic_identities: &[&'static str],
        has_const_param: bool,
        inline: bool,
        passthrough: bool,
        build_ty: fn(&mut Types) -> DataType,
        build_reference_ty: fn(&mut Types) -> DataType,
    ) -> DataType {
        let location = Location::caller().to_owned();
        self.instantiate_params(
            NamedId::declaration(marker, label, key),
            name,
            module_path,
            Cow::Borrowed(generics),
            docs,
            deprecated,
            build_attributes,
            params,
            instantiation_generic_identities,
            has_const_param,
            inline,
            passthrough,
            location,
            &build_ty,
            &build_reference_ty,
        )
    }

    /// [`Types::define_instantiation_params`] with owned declarations.
    ///
    /// Only the derived implementation's generic-default path needs this: a
    /// parameter default can name another parameter (`U = T`), so its
    /// `GenericDefinition` list is resolved at runtime and cannot be a
    /// `&'static` slice.
    #[doc(hidden)]
    #[track_caller]
    #[allow(clippy::too_many_arguments)]
    pub fn define_instantiation_params_owned(
        &mut self,
        marker: TypeId,
        label: &'static str,
        key: Option<(&'static str, u32)>,
        name: &'static str,
        module_path: &'static str,
        generics: Cow<'static, [GenericDefinition]>,
        docs: &'static str,
        deprecated: Option<Deprecated>,
        build_attributes: Option<BuildAttributes>,
        params: &[InstantiationParam],
        instantiation_generic_identities: &[&'static str],
        has_const_param: bool,
        inline: bool,
        passthrough: bool,
        build_ty: fn(&mut Types) -> DataType,
        build_reference_ty: fn(&mut Types) -> DataType,
    ) -> DataType {
        let location = Location::caller().to_owned();
        self.instantiate_params(
            NamedId::declaration(marker, label, key),
            name,
            module_path,
            generics,
            docs,
            deprecated.as_ref(),
            build_attributes,
            params,
            instantiation_generic_identities,
            has_const_param,
            inline,
            passthrough,
            location,
            &build_ty,
            &build_reference_ty,
        )
    }

    /// [`Types::define_instantiation_params`] for a built-in `impl_ndt!`
    /// implementation.
    ///
    /// Every argument that does not depend on the concrete type arguments is in
    /// `declaration`, which the macro keeps in a `static` alongside its unique
    /// [`crate::__internal::Id`]. Standard passthrough containers (`Vec`,
    /// `HashMap`, `Box`, ...) build their inner datatype directly from `params`
    /// here instead of monomorphising `Types::define::<...>` per element type.
    #[track_caller]
    pub(crate) fn define_builtin(
        &mut self,
        declaration: &'static BuiltinDeclaration,
        params: &[crate::__internal::BuiltinParam],
        body: BuiltinBody,
    ) -> DataType {
        let location = Location::caller().to_owned();
        let id_version = NamedId::static_declaration(
            std::ptr::from_ref(&declaration.id).addr(),
            declaration.id.name,
            None,
        );

        // Built-in `impl_ndt!` types have at most 4 type parameters; keep the
        // resolved slice on the stack so repeated calls allocate nothing.
        const STACK: usize = 4;
        if params.len() <= STACK {
            let mut param_buf = [
                InstantiationParam::Skipped,
                InstantiationParam::Skipped,
                InstantiationParam::Skipped,
                InstantiationParam::Skipped,
            ];
            let mut id_buf = [""; STACK];
            let mut def_buf: [fn(&mut Types) -> DataType; STACK] = [crate::__internal::skip; STACK];
            for (i, param) in params.iter().enumerate() {
                match *param {
                    crate::__internal::BuiltinParam::Resolved(name, identity_fn, definition) => {
                        let identity = identity_fn();
                        id_buf[i] = identity;
                        def_buf[i] = definition;
                        param_buf[i] = InstantiationParam::Resolved {
                            name,
                            identity,
                            definition,
                        };
                    }
                    crate::__internal::BuiltinParam::Generic(name, identity_fn) => {
                        id_buf[i] = identity_fn();
                        param_buf[i] = InstantiationParam::Generic { name };
                    }
                }
            }
            let param_slice = &param_buf[..params.len()];
            let id_slice = &id_buf[..params.len()];
            let build_ty = |types: &mut Types| match body {
                BuiltinBody::Custom(f, _) => f(types),
                BuiltinBody::List { unique } => {
                    if let Some(slots) = types.take_nested_slot() {
                        types.with_generic_substitution(&slots, |types| {
                            crate::r#type::impls::list(types, id_buf[0], def_buf[0], unique, None)
                        })
                    } else {
                        crate::r#type::impls::list(types, id_buf[0], def_buf[0], unique, None)
                    }
                }
                BuiltinBody::Map => {
                    // When a 2-param map runs inside an inlined 1-param wrapper
                    // (e.g. `#[specta(inline)] b: Wrapper<HashMap<String, T>>`), the
                    // outer scope holds one `Nested` slot carrying the map's own slots;
                    // unwrap it only when a single unconsumed slot remains so top-level
                    // `HashMap<Vec<K>, V>` keeps both slots for `key` and `value`.
                    if types.has_single_unconsumed_nested_slot()
                        && let Some(slots) = types.take_nested_slot()
                    {
                        types.with_generic_substitution(&slots, |types| {
                            crate::r#type::impls::map(
                                types, id_buf[0], def_buf[0], id_buf[1], def_buf[1],
                            )
                        })
                    } else {
                        crate::r#type::impls::map(
                            types, id_buf[0], def_buf[0], id_buf[1], def_buf[1],
                        )
                    }
                }
                BuiltinBody::Wrapper => types.define_with(id_buf[0], def_buf[0]),
            };
            let build_reference_ty = |types: &mut Types| match body {
                BuiltinBody::Custom(_, f) => f(types),
                _ => build_ty(types),
            };
            return self.instantiate_params(
                id_version,
                declaration.name,
                declaration.module_path,
                Cow::Borrowed(declaration.generics),
                "",
                None,
                None,
                param_slice,
                id_slice,
                declaration.has_const_param,
                declaration.inline,
                declaration.passthrough,
                location,
                &build_ty,
                &build_reference_ty,
            );
        }

        let BuiltinBody::Custom(build_ty, build_reference_ty) = body else {
            unreachable!("passthrough builtins have at most 2 type parameters");
        };
        let mut resolved_params = Vec::with_capacity(params.len());
        let mut identities = Vec::with_capacity(params.len());
        for param in params {
            match *param {
                crate::__internal::BuiltinParam::Resolved(name, identity_fn, definition) => {
                    let identity = identity_fn();
                    identities.push(identity);
                    resolved_params.push(InstantiationParam::Resolved {
                        name,
                        identity,
                        definition,
                    });
                }
                crate::__internal::BuiltinParam::Generic(name, identity_fn) => {
                    identities.push(identity_fn());
                    resolved_params.push(InstantiationParam::Generic { name });
                }
            }
        }
        self.instantiate_params(
            id_version,
            declaration.name,
            declaration.module_path,
            Cow::Borrowed(declaration.generics),
            "",
            None,
            None,
            &resolved_params,
            &identities,
            declaration.has_const_param,
            declaration.inline,
            declaration.passthrough,
            location,
            &build_ty,
            &build_reference_ty,
        )
    }

    /// Whether `id` already has a completed definition at `version` or newer.
    ///
    /// A completed definition cannot be replaced by a build at an equal or lower
    /// version, so a repeated resolution can reuse it. An in-progress
    /// placeholder deliberately reports `false`: it is the recursion case,
    /// which still has to hand out a reference from inside the build.
    pub(crate) fn is_completed(&self, id: &NamedId, version: u32) -> bool {
        self.types
            .get(id)
            .is_some_and(|slot| slot.is_done() && slot.version() >= version)
    }

    /// Re-resolves an inline use site whose expansion is known not to recurse.
    ///
    /// This reproduces the inline branch of [`NamedDataType::init`]: it enters
    /// the same context, records the same frame and builds the same datatype.
    /// It skips the step that makes a repeat expensive — resolving the concrete
    /// generic arguments — because the recorded expansion proves they cannot
    /// recurse and are therefore not needed for cycle detection. The frame has
    /// no datatypes, so it also needs no allocation; it is only a safety net in
    /// case a site unexpectedly reaches itself.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn repeat_inline_expansion(
        &mut self,
        id: NamedId,
        identities: &[&'static str],
        caller_inline: bool,
        child_inline: bool,
        passthrough: bool,
        wrap_inline: bool,
        build_ty: &dyn Fn(&mut Types) -> DataType,
    ) -> DataType {
        let expand = |types: &mut Types| {
            let prev_inline = (types.should_inline != child_inline)
                .then(|| mem::replace(&mut types.should_inline, child_inline));
            types.push_inline_frame(id.clone(), identities, None);
            let result = panic::catch_unwind(AssertUnwindSafe(|| build_ty(types)));
            if let Some(prev_inline) = prev_inline {
                types.should_inline = prev_inline;
            }
            types.pop_inline_frame();

            let dt = match result {
                Ok(DataType::Reference(reference)) if passthrough && !caller_inline => {
                    return reference;
                }
                Ok(dt) => Box::new(dt),
                Err(payload) => panic::resume_unwind(payload),
            };
            Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Inline { dt },
            })
        };

        let reference = if wrap_inline {
            datatype::inline(self, expand)
        } else {
            expand(self)
        };
        DataType::Reference(reference)
    }

    /// The shared body of the two instantiation entry points.
    #[allow(clippy::too_many_arguments)]
    fn instantiate_params(
        &mut self,
        (id, version): (NamedId, u32),
        name: &'static str,
        module_path: &'static str,
        generics: Cow<'static, [GenericDefinition]>,
        docs: &'static str,
        deprecated: Option<&Deprecated>,
        build_attributes: Option<BuildAttributes>,
        params: &[InstantiationParam],
        instantiation_generic_identities: &[&'static str],
        has_const_param: bool,
        inline: bool,
        passthrough: bool,
        location: Location<'static>,
        build_ty: &dyn Fn(&mut Types) -> DataType,
        build_reference_ty: &dyn Fn(&mut Types) -> DataType,
    ) -> DataType {
        // An inline use site that already expanded without recursion can reuse
        // that fact: it does not need its concrete arguments for cycle
        // detection, so it can skip resolving them and pushing a full frame.
        // A substitution scope changes how the arguments resolve, so it keeps
        // the full path.
        if (inline || passthrough) && self.generic_substitutions.is_empty() {
            let caller_inline = if inline { true } else { self.should_inline };
            let child_inline = passthrough && caller_inline;
            if self.is_completed(&id, version)
                && self.is_known_non_recursive(
                    &id,
                    version,
                    instantiation_generic_identities,
                    child_inline,
                )
                && !self.stack.iter().any(|frame| frame.id == id)
            {
                return self.repeat_inline_expansion(
                    id,
                    instantiation_generic_identities,
                    caller_inline,
                    child_inline,
                    passthrough,
                    inline,
                    build_ty,
                );
            }
        }

        let generic_substitution_base = self.generic_substitution_cursor();
        let mut instantiation_generics = Vec::with_capacity(params.len());

        for param in params {
            match param {
                InstantiationParam::Resolved {
                    name,
                    identity,
                    definition,
                } => {
                    instantiation_generics.push((
                        Generic::new((*name).into()),
                        self.define_param_with(identity, *definition),
                    ));
                }
                InstantiationParam::Generic { name } => {
                    let generic = Generic::new((*name).into());
                    instantiation_generics.push((generic.clone(), DataType::Generic(generic)));
                }
                InstantiationParam::Skipped => self.skip_param_slot(),
            }
        }

        // A named (not inline, not passthrough) declaration that is already
        // complete always resolves to the same use-site reference, so skip
        // building the metadata scaffolding. An inline request in the caller's
        // context still has to expand the body, so it keeps the full path.
        if !inline && !passthrough && !self.should_inline && self.is_completed(&id, version) {
            // `NamedDataType::init` rewinds the substitution scope to the base
            // before checking the slot and `init_instantiation` restores it to
            // the position the parameters left. A build that does not run still
            // performs both rewinds, clearing the consumed flags in that range,
            // so do the same here.
            let generic_substitution_after = self.generic_substitution_cursor();
            self.set_generic_substitution_cursor(generic_substitution_base);
            self.set_generic_substitution_cursor(generic_substitution_after);

            return Reference::Named(NamedReference {
                id,
                inner: NamedReferenceType::Reference {
                    generics: instantiation_generics,
                },
            })
            .into();
        }

        let instantiation = Instantiation {
            id,
            version,
            name,
            module_path,
            generics,
            docs,
            deprecated,
            build_attributes,
            has_const_param,
            inline,
            passthrough,
            instantiation_generics,
            instantiation_generic_identities,
            generic_substitution_base,
            generic_substitution_after: self.generic_substitution_cursor(),
            location,
            build_ty,
            build_reference_ty,
        };
        self.instantiate(instantiation)
    }

    /// Builds the named datatype one instantiation describes.
    ///
    /// Every argument is fixed by the concrete arguments, so this — the metadata
    /// builder and the inline wrapping — is compiled once here instead of once
    /// per monomorphised `definition`.
    fn instantiate(&mut self, instantiation: Instantiation<'_>) -> DataType {
        if instantiation.inline {
            return datatype::inline(self, |types| types.init_instantiation(instantiation));
        }

        self.init_instantiation(instantiation)
    }

    /// [`Types::instantiate`] with the inline context already entered.
    fn init_instantiation(&mut self, instantiation: Instantiation<'_>) -> DataType {
        let Instantiation {
            id,
            version,
            name,
            module_path,
            generics,
            docs,
            deprecated,
            build_attributes,
            has_const_param,
            inline,
            passthrough,
            instantiation_generics,
            instantiation_generic_identities,
            generic_substitution_base,
            generic_substitution_after,
            location,
            build_ty,
            build_reference_ty,
        } = instantiation;

        let build_ndt = |types: &mut Types, ndt: &mut NamedDataType| {
            ndt.name = Cow::Borrowed(name);
            ndt.module_path = Cow::Borrowed(module_path);
            ndt.generics = generics.clone();
            ndt.docs = Cow::Borrowed(docs);
            ndt.deprecated = deprecated.cloned();
            if let Some(build_attributes) = build_attributes {
                build_attributes(types, &mut ndt.attributes);
            }
            if !inline && !passthrough {
                ndt.ty = Some(build_reference_ty(types));
            }
        };

        let reference = NamedDataType::init(
            id,
            version,
            instantiation_generics,
            instantiation_generic_identities,
            has_const_param,
            passthrough,
            generic_substitution_base,
            location,
            self,
            &build_ndt,
            build_ty,
        );

        self.set_generic_substitution_cursor(generic_substitution_after);

        DataType::Reference(reference)
    }

    /// Resolves the next positional slot of the innermost substitution scope,
    /// like [`Types::define`].
    ///
    /// The derive and the built-in impl macros resolve each of their own type
    /// parameters through this method, in parameter order, so a parameter that
    /// is instantiated with the same concrete type as a sibling still maps to
    /// its own slot. Parameters that are not resolved at all (`#[specta(skip)]`,
    /// unused) are stepped over with [`Types::skip_param_slot`] so the remaining
    /// parameters stay aligned.
    #[doc(hidden)]
    pub fn define_param<T: Type + ?Sized>(&mut self) -> DataType {
        self.define_param_with(std::any::type_name::<T>(), T::definition)
    }

    /// The non-generic body of [`Types::define_param`].
    pub(crate) fn define_param_with(
        &mut self,
        name: &'static str,
        f: fn(&mut Types) -> DataType,
    ) -> DataType {
        let nested = {
            let Some(scope) = self.generic_substitutions.last_mut() else {
                return f(self);
            };

            // A type alias can reorder or fix arguments without changing the
            // field's source syntax. Match a concrete parameter by name when
            // exactly one unconsumed slot names it; duplicate concrete types
            // stay positional because their names cannot distinguish them.
            let matches = scope
                .slots
                .iter()
                .enumerate()
                .filter(|(index, slot)| {
                    !scope.consumed.get(*index).copied().unwrap_or(true)
                        && slot.name() == Some(name)
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();

            if let [index] = matches.as_slice() {
                return match scope.take_index(*index) {
                    Some(GenericSubstitutionSlot::Generic { generic, .. }) => {
                        DataType::Generic(generic)
                    }
                    _ => unreachable!("a name-matched slot is always a generic"),
                };
            }

            scope.skip_consumed();
            let next = scope.slots.get(scope.cursor).cloned();
            match next {
                Some(GenericSubstitutionSlot::Generic {
                    name: slot_name, ..
                }) if matches.is_empty() && slot_name != name => {
                    // This slot belongs to a different enclosing parameter.
                    // An alias may have inserted an argument that has no slot.
                    None
                }
                Some(GenericSubstitutionSlot::Generic { .. }) => match scope.take_slot() {
                    Some(GenericSubstitutionSlot::Generic { generic, .. }) => {
                        return DataType::Generic(generic);
                    }
                    _ => unreachable!("selected a generic slot"),
                },
                Some(GenericSubstitutionSlot::Nested(_)) => match scope.take_slot() {
                    Some(GenericSubstitutionSlot::Nested(slots)) => Some(slots),
                    _ => unreachable!("selected a nested slot"),
                },
                Some(GenericSubstitutionSlot::Skip) | None => {
                    scope.take_slot();
                    None
                }
            }
        };

        match nested {
            Some(slots) => self.with_generic_substitution_fn(&slots, f),
            None => f(self),
        }
    }

    /// Steps over one positional slot of the innermost substitution scope.
    ///
    /// Used for a type parameter a generated implementation does not resolve,
    /// so the parameters after it still line up with their slots.
    #[doc(hidden)]
    pub fn skip_param_slot(&mut self) {
        if let Some(scope) = self.generic_substitutions.last_mut() {
            scope.take_slot();
        }
    }

    /// Whether the innermost scope has exactly one unconsumed slot and it is `Nested`.
    fn has_single_unconsumed_nested_slot(&self) -> bool {
        let Some(scope) = self.generic_substitutions.last() else {
            return false;
        };
        let mut unconsumed = scope
            .slots
            .iter()
            .enumerate()
            .filter(|(i, _)| !scope.consumed.get(*i).copied().unwrap_or(true));
        matches!(
            unconsumed.next(),
            Some((_, GenericSubstitutionSlot::Nested(_)))
        ) && unconsumed.next().is_none()
    }

    /// Takes the slot at the cursor if it is a compound argument's nested scope.
    fn take_nested_slot(&mut self) -> Option<Vec<GenericSubstitutionSlot>> {
        let scope = self.generic_substitutions.last_mut()?;
        scope.skip_consumed();

        let Some(GenericSubstitutionSlot::Nested(_)) = scope.slots.get(scope.cursor) else {
            return None;
        };

        match scope.take_slot() {
            Some(GenericSubstitutionSlot::Nested(slots)) => Some(slots),
            _ => unreachable!("checked the current slot is nested"),
        }
    }

    /// Takes the first unconsumed innermost slot whose concrete type name is
    /// `name`. Distinct concrete types stay order-independent, and a slot
    /// consumed out of order is never handed out twice.
    fn take_substitution(&mut self, name: &'static str) -> Option<Generic> {
        let scope = self.generic_substitutions.last_mut()?;

        let index = scope.slots.iter().enumerate().find_map(|(index, slot)| {
            (!scope.consumed.get(index).copied().unwrap_or(true) && slot.name() == Some(name))
                .then_some(index)
        })?;

        match scope.take_index(index)? {
            GenericSubstitutionSlot::Generic { generic, .. } => Some(generic),
            _ => None,
        }
    }

    /// Whether any active scope holds a slot that could be matched.
    fn has_possible_substitution(&self) -> bool {
        self.generic_substitutions
            .iter()
            .any(|scope| !scope.slots.is_empty())
    }

    /// Returns the cursor of the innermost active substitution scope.
    ///
    /// Used by the derive and the built-in impl macros to rewind a scope to the
    /// position it held before a type's generic arguments were resolved. The
    /// passthrough impls resolve those arguments more than once (once for the
    /// use-site reference and once while inlining), and each traversal must
    /// start from the same slot or they would desynchronise.
    #[doc(hidden)]
    pub fn generic_substitution_cursor(&self) -> usize {
        self.generic_substitutions
            .last()
            .map_or(0, |scope| scope.cursor)
    }

    /// Rewinds the innermost active substitution scope to `cursor`.
    #[doc(hidden)]
    pub fn set_generic_substitution_cursor(&mut self, cursor: usize) {
        if let Some(scope) = self.generic_substitutions.last_mut() {
            scope.cursor = cursor.min(scope.slots.len());
            // Re-resolving from an earlier point must make those slots
            // available again, including slots consumed out of order by a
            // name match.
            for consumed in &mut scope.consumed[scope.cursor..] {
                *consumed = false;
            }
        }
    }

    /// Runs `f` with `substitutions` active for the duration of the call.
    ///
    /// `substitutions` holds one [`GenericSubstitutionSlot`] per type argument
    /// of the type being resolved, in source order. While active,
    /// [`Types::define_param`] consumes them positionally and [`Types::define`]
    /// matches them by [`std::any::type_name`] in the **innermost** scope only,
    /// so a nested declaration cannot pick up an enclosing parameter. Scopes
    /// nest: the innermost scope is consulted first.
    ///
    /// A `Type` implementation must therefore resolve its generic arguments in
    /// the order the slots were built in, so that the argument the caller passes
    /// at a given position lines up with the slot for that position. The derive
    /// builds the slots in the field type's argument order (or, for a field type
    /// it cannot analyse, in the container's parameter order); generated
    /// implementations get the alignment for free by resolving each parameter
    /// with [`Types::define_param`], stepping over unresolved ones with
    /// [`Types::skip_param_slot`]. Hand-written implementations resolve each
    /// argument with [`Types::define`], which falls back to matching by name.
    ///
    /// The scope is restored on unwind (the panic is then re-raised) so a panic
    /// in a nested resolution cannot leak substitutions into the surrounding
    /// scope.
    #[doc(hidden)]
    pub fn with_generic_substitution<R>(
        &mut self,
        substitutions: &[GenericSubstitutionSlot],
        f: impl FnOnce(&mut Types) -> R,
    ) -> R {
        // An empty scope exists only to hide enclosing scopes. When no enclosing
        // scope can match anything the scope is a no-op, which is the common case
        // for field types that do not mention a parameter.
        if substitutions.is_empty() && !self.has_possible_substitution() {
            return f(self);
        }

        self.generic_substitutions.push(GenericSubstitution {
            slots: substitutions.to_vec(),
            consumed: vec![false; substitutions.len()],
            cursor: 0,
        });
        let result = panic::catch_unwind(AssertUnwindSafe(|| f(self)));
        self.generic_substitutions.pop();
        match result {
            Ok(result) => result,
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    /// Records that an inline use site expanded to the end without recursion.
    ///
    /// Later resolutions of the same identity, concrete arguments and inline
    /// context can skip rebuilding the arguments and frame: the recorded
    /// expansion proves there is no cycle to break. A site whose expansion
    /// reported a cycle is never recorded, so recursive types keep taking the
    /// full path.
    pub(crate) fn record_inline_expansion(
        &mut self,
        id: &NamedId,
        version: u32,
        identities: &[&'static str],
        inlined_children: bool,
    ) {
        let sites = self.inline_expansions.entry(id.clone()).or_default();
        if sites.iter().any(|site| {
            site.version == version
                && site.inlined_children == inlined_children
                && site.identities.as_ref() == identities
        }) {
            return;
        }
        sites.push(InlineExpansion {
            version,
            identities: identities.into(),
            inlined_children,
        });
    }

    /// Whether this use site is known to expand without recursion.
    pub(crate) fn is_known_non_recursive(
        &self,
        id: &NamedId,
        version: u32,
        identities: &[&'static str],
        inlined_children: bool,
    ) -> bool {
        self.inline_expansions.get(id).is_some_and(|sites| {
            sites.iter().any(|site| {
                site.version == version
                    && site.inlined_children == inlined_children
                    && site.identities.as_ref() == identities
            })
        })
    }

    /// Records `id` with its generic arguments as an inline use site that is
    /// currently being expanded.
    pub(crate) fn push_inline_frame(
        &mut self,
        id: NamedId,
        generic_identities: &[&'static str],
        generics: Option<Vec<(Generic, DataType)>>,
    ) {
        let identities = self.stack_identities.len();
        self.stack_identities.extend_from_slice(generic_identities);

        self.stack.push(InlineResolutionFrame {
            id,
            identities: identities..self.stack_identities.len(),
            generics,
        });
    }

    /// Removes the most recently pushed inline use site.
    pub(crate) fn pop_inline_frame(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };

        self.stack_identities.truncate(frame.identities.start);
    }

    /// Returns the oldest frame that is the same use site as `id` with
    /// `generic_identities` and `generics`, if the current expansion is
    /// recursively reaching itself.
    pub(crate) fn inline_cycle_start(
        &self,
        id: &NamedId,
        generic_identities: &[&'static str],
        generics: &[(Generic, DataType)],
    ) -> Option<usize> {
        self.stack
            .iter()
            .position(|frame| frame.is_use_site(self, id, generic_identities, generics))
    }

    /// [`Types::with_generic_substitution`] taking a function pointer.
    ///
    /// The generic form monomorphises its whole body — `catch_unwind` machinery
    /// included — once per closure type. Generated implementations call it once
    /// per field, so a crate with many instantiations pays for thousands of
    /// near-identical copies. A `fn` pointer is a single type, so this keeps one
    /// copy of the body in this crate; non-capturing closures coerce to it and
    /// each call site pays one indirect call instead.
    #[doc(hidden)]
    pub fn with_generic_substitution_fn(
        &mut self,
        substitutions: &[GenericSubstitutionSlot],
        f: fn(&mut Types) -> DataType,
    ) -> DataType {
        self.with_generic_substitution(substitutions, f)
    }

    /// Transforms the explicitly registered top-level roots.
    ///
    /// Graph transformations that change datatypes must use this in addition
    /// to [`Types::map`], otherwise a root can keep referring to the
    /// pre-transformation shape.
    pub fn map_roots<F>(mut self, f: F) -> Self
    where
        F: FnMut(DataType) -> DataType,
    {
        self.roots = std::mem::take(&mut self.roots).into_iter().map(f).collect();
        self
    }

    /// Returns the concrete datatypes explicitly registered as top-level roots.
    ///
    /// Named dependencies discovered while resolving a root are available
    /// through the normal type iterators and are not repeated here.
    pub fn roots(&self) -> impl ExactSizeIterator<Item = &'_ DataType> {
        self.roots.iter()
    }

    /// Applies `format` to this collection and returns the graph to render.
    ///
    /// This is the single formatting traversal shared by every exporter:
    ///
    /// - [`Format::map_types`] runs exactly once, and its result is the graph
    ///   used for the rest of the walk, including the [`Types`] passed to
    ///   [`Format::map_type`].
    /// - [`Format::map_type`] runs once on each root and each named
    ///   declaration body, then once on each structural child that the formatter
    ///   left unchanged (an equal result, borrowed or owned): list elements,
    ///   map keys and values, tuple elements, intersections, struct and enum
    ///   fields, inline payloads, and the generic arguments of a named
    ///   reference. Declaration bodies and generic defaults are skipped when
    ///   [`Format::map_types_formats_declarations`] returns `true`, because
    ///   `map_types` already produced them in their final shape.
    /// - A result that differs from the node it replaced, owned or borrowed, is
    ///   used as-is and its subtree is not visited again. A formatter that
    ///   rewrites a whole subtree therefore owns it, and its result is not
    ///   formatted a second time.
    /// - A result equal to the input (the common `Cow::Owned(dt.clone())` for a
    ///   node the formatter does not touch, or `Cow::Borrowed(dt)`) is treated
    ///   as unchanged and its children are visited. A formatter can therefore
    ///   rewrite only leaves without having to return `Borrowed` for everything
    ///   else.
    /// - [`DataType::Generic`] placeholders are never passed to the formatter;
    ///   they are substituted by the declaration that owns them.
    /// - A named reference is not followed; the referenced declaration's body is
    ///   mapped once by the declaration walk instead of once per use.
    ///
    /// A node the formatter leaves unchanged stays borrowed: only the nodes a
    /// formatter actually rewrites are cloned, and a graph
    /// [`Format::map_types`] returned by value is reused instead of being cloned
    /// again.
    ///
    /// Exporters that need to render fragments outside a whole graph should
    /// format the graph first and pass the result to their fragment renderer.
    pub fn format(&self, format: &dyn Format) -> Result<Self, FormatError> {
        let mapped = format.map_types(self)?;
        let source = mapped.as_ref();

        // Format against `source` first, borrowing every node the formatter
        // leaves alone, and only then move or clone the graph. An unchanged
        // declaration body is therefore never cloned, and a graph `map_types`
        // already produced is reused instead of cloned a second time.
        //
        // One path is reused for the whole walk: it only holds the root and the
        // segment stack, and every use site resets it, so a graph does not
        // allocate a path vector per declaration and per generic default.
        let mut path = FormatPath::new(PathRoot::Index(0));
        let roots = source
            .roots
            .iter()
            .enumerate()
            .map(|(index, root)| {
                // A root is often the reference produced by register, so name
                // the declaration it targets instead of only its position.
                path.reset(match root {
                    DataType::Reference(Reference::Named(reference)) => source
                        .get(reference)
                        .map_or(PathRoot::Index(index), PathRoot::Named),
                    _ => PathRoot::Index(index),
                });
                format_datatype(root, source, format, &mut path)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let roots_changed = roots.iter().any(|root| matches!(root, Cow::Owned(_)));
        let roots =
            roots_changed.then(|| roots.into_iter().map(Cow::into_owned).collect::<Vec<_>>());

        // Hand the formatter each body as it is stored in `source`, the graph
        // `map_type` receives, so a formatter can recognise a declaration body
        // by address instead of comparing it with every declaration.
        let mut bodies = Vec::new();
        let declarations = (!format.map_types_formats_declarations())
            .then(|| source.iter_references())
            .into_iter()
            .flatten();
        for (reference, ndt) in declarations {
            let mut defaults = Vec::new();
            for (index, generic) in ndt.generics.iter().enumerate() {
                let Some(default) = generic.default.as_ref() else {
                    continue;
                };
                path.reset(PathRoot::GenericDefault(ndt, generic.name.as_ref()));
                if let Cow::Owned(default) = format_datatype(default, source, format, &mut path)? {
                    defaults.push((index, default));
                }
            }

            path.reset(PathRoot::Named(ndt));
            let ty = ndt
                .ty
                .as_ref()
                .map(|ty| format_datatype(ty, source, format, &mut path))
                .transpose()?;

            // Only replace what formatting actually changed; most declarations
            // are left alone, and rebinding their generics would unbind them.
            let ty = match ty {
                Some(Cow::Owned(ty)) => Some(ty),
                Some(Cow::Borrowed(_)) | None => None,
            };
            if !defaults.is_empty() || ty.is_some() {
                bodies.push((reference, ty, defaults));
            }
        }

        let mut output = match mapped {
            Cow::Owned(types) => types,
            Cow::Borrowed(types) => types.clone(),
        };
        if let Some(roots) = roots {
            output.roots = roots;
        }
        for (reference, ty, defaults) in bodies {
            let Some(target) = output.get_mut(&reference) else {
                continue;
            };
            for (index, default) in defaults {
                if let Some(generic) = target.generics.to_mut().get_mut(index) {
                    generic.default = Some(default);
                }
            }
            if let Some(ty) = ty {
                target.ty = Some(ty);
            }
        }

        Ok(output)
    }

    /// Registers `ndt` as a new declaration and returns the [`NamedReference`]
    /// that identifies it.
    ///
    /// Every call declares a distinct type, even if `ndt` equals one already
    /// registered. To refer to the declaration from its own body, declare it
    /// first and fill it in through [`Types::get_mut`]; see
    /// [`NamedDataType::new`].
    pub fn declare(&mut self, ndt: NamedDataType) -> NamedReference {
        let reference = NamedReference {
            id: NamedId::dynamic(),
            inner: NamedReferenceType::Reference {
                generics: Vec::new(),
            },
        };
        self.types.insert(
            reference.id.clone(),
            Slot::Done {
                version: 0,
                ndt: Box::new(ndt),
            },
        );
        self.len += 1;
        reference
    }

    /// Returns whether `dt` is the body of one of the completed declarations
    /// in this collection, compared by address.
    ///
    /// [`Types::format`] hands a [`Format`] each declaration body as it is
    /// stored in the graph the format mapped, so this tells a format that it is
    /// looking at a declaration rather than a copy or a nested datatype. An equal
    /// datatype stored anywhere else is not a body.
    ///
    /// The first call indexes the bodies; later calls are constant time until
    /// the collection is next modified.
    pub fn is_declaration_body(&self, dt: &DataType) -> bool {
        self.types.bodies().contains(&Slots::body_key(dt))
    }

    /// Gets the named datatype targeted by a [`NamedReference`].
    ///
    /// Returns `None` if the reference is unknown or currently only has an
    /// internal placeholder entry.
    pub fn get(&self, r: &NamedReference) -> Option<&NamedDataType> {
        self.types.get(&r.id)?.ndt()
    }

    /// Gets the named datatype targeted by a [`NamedReference`] mutably.
    ///
    /// A declaration's identity is its key in the collection, not part of the
    /// value, so any edit — including replacing the whole value — keeps
    /// references to this declaration resolving here.
    ///
    /// Returns `None` when the reference is unknown or currently only has an
    /// internal placeholder entry.
    pub fn get_mut(&mut self, r: &NamedReference) -> Option<&mut NamedDataType> {
        self.types.get_mut(&r.id)?.ndt_mut()
    }

    /// Returns the number of completed named datatypes in the collection.
    ///
    /// Roots registered with [`Types::register`] are not named datatypes and
    /// are not counted; iterate [`Types::roots`] for those. This is why the
    /// count is named explicitly rather than `len`: a collection holding only a
    /// root has no entries here.
    pub fn named_len(&self) -> usize {
        debug_assert_eq!(
            self.len,
            self.types.values().filter(|slot| slot.is_done()).count(),
            "Types count logic mismatch"
        );

        self.len
    }

    /// Returns `true` when the collection holds no named datatypes.
    ///
    /// This matches the usual collection meaning of `is_empty`: roots
    /// registered with [`Types::register`] are not named datatypes and do not
    /// affect it. Use [`Types::has_roots`] to ask whether anything was
    /// registered for export.
    ///
    /// Every named entry counts, including a container-inline declaration such
    /// as `Vec`'s, whose body is `None` and which therefore has no standalone
    /// declaration to render.
    pub fn is_empty(&self) -> bool {
        self.named_len() == 0
    }

    /// Returns `true` when at least one root has been registered.
    ///
    /// Roots are the datatypes passed to [`Types::register`], including
    /// anonymous shapes such as primitives and references. Exporters that build
    /// a document from a single root, such as JSON Schema, use them as the
    /// entry point.
    pub fn has_roots(&self) -> bool {
        !self.roots.is_empty()
    }

    /// Merges types from another collection into this one.
    ///
    /// Entries are merged by identity. A placeholder from `other` is never
    /// imported, a completed entry beats one still being built, a higher keyed
    /// version beats a lower one, and `self` wins a tie.
    pub fn extend(&mut self, other: &Self) {
        enum Action {
            Keep,
            Insert,
            /// Remember a completed definition for a build that may panic.
            OfferFallback,
        }

        self.roots.extend(other.roots.iter().cloned());
        for (id, incoming) in other.types.iter() {
            let action = match self.types.get(id) {
                None => {
                    if incoming.is_done() {
                        Action::Insert
                    } else {
                        // A build belongs to the collection that started it and
                        // will never publish into this one.
                        Action::Keep
                    }
                }
                Some(existing) => match (existing.is_done(), incoming.is_done()) {
                    // Never import a placeholder.
                    (_, false) => Action::Keep,
                    // Both are complete: the higher version wins and an equal
                    // version keeps `self`.
                    (true, true) if incoming.version() > existing.version() => Action::Insert,
                    (true, true) => Action::Keep,
                    // A completed definition replaces an in-progress one at the
                    // same or a higher version.
                    (false, true) if incoming.version() >= existing.version() => Action::Insert,
                    // A lower version would be superseded by the build in
                    // progress, so keep it in case that build panics.
                    (false, true) => Action::OfferFallback,
                },
            };

            match action {
                Action::Keep => {}
                Action::Insert => {
                    let was_done = self.types.get(id).is_some_and(Slot::is_done);
                    self.len = self.len - usize::from(was_done) + 1;
                    self.types.insert(id.clone(), incoming.clone());
                }
                Action::OfferFallback => {
                    if let Some(slot) = self.types.get_mut(id) {
                        slot.offer_fallback(incoming);
                    }
                }
            }
        }
    }

    /// Sorts completed named datatypes into a consistent order and returns an iterator.
    ///
    /// The sort order is not guaranteed to remain identical between releases but is designed to stay stable,
    /// so that between multiple runs of the exporter you get the same type in the same order in the file.
    ///
    /// This method allocates a temporary vector to sort the collection. Prefer
    /// [`Types::iter_unsorted`] if the order does not matter.
    pub fn iter_sorted(&self) -> impl ExactSizeIterator<Item = &'_ NamedDataType> {
        let mut v = self
            .types
            .values()
            .filter_map(Slot::ndt)
            .collect::<Vec<_>>();
        assert_eq!(v.len(), self.len, "Types count logic mismatch");
        v.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then(a.module_path.cmp(&b.module_path))
                .then(a.location.cmp(&b.location))
                // Macro twins share all of the above. Their bodies usually
                // differ, which gives duplicate-name errors a stable order;
                // declaring identical twins in one expansion remains
                // unspecified.
                .then_with(|| format!("{:?}", a.ty).cmp(&format!("{:?}", b.ty)))
        });
        v.into_iter()
    }

    /// Returns an unsorted iterator over completed named datatypes.
    pub fn iter_unsorted(&self) -> impl ExactSizeIterator<Item = &NamedDataType> {
        UnsortedIter {
            iter: self.types.iter(),
            count: self.len,
        }
    }

    /// Returns an unsorted iterator over completed named datatypes, each with
    /// the [`NamedReference`] that identifies it.
    ///
    /// A [`NamedDataType`] is only the declaration's contents, so use this
    /// when a declaration must be referred to or used as a key. The references
    /// carry no generic arguments.
    pub fn iter_references(&self) -> impl Iterator<Item = (NamedReference, &NamedDataType)> {
        self.types.iter().filter_map(|(id, slot)| {
            let reference = NamedReference {
                id: id.clone(),
                inner: NamedReferenceType::Reference {
                    generics: Vec::new(),
                },
            };
            slot.ndt().map(|ndt| (reference, ndt))
        })
    }

    /// Mutably modifies each [`NamedDataType`] in the collection.
    ///
    /// Identity is the entry's key, so replacing a whole value does not redirect
    /// references to it.
    pub fn for_each_named_mut<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut NamedDataType),
    {
        for ndt in self.types.values_mut().filter_map(Slot::ndt_mut) {
            f(ndt);
        }
    }

    /// Transforms each [`NamedDataType`] in the collection.
    ///
    /// The entry's identity is its key in the collection and is therefore
    /// unaffected by what the callback returns.
    pub fn map<F>(mut self, mut f: F) -> Self
    where
        F: FnMut(NamedDataType) -> NamedDataType,
    {
        *self.types = std::mem::take(&mut *self.types)
            .into_iter()
            .map(|(id, slot)| {
                let slot = match slot {
                    Slot::Done { version, ndt } => Slot::Done {
                        version,
                        ndt: Box::new(f(*ndt)),
                    },
                    building => building,
                };
                (id, slot)
            })
            .collect();
        self
    }
}

/// Applies `format` to `dt`, then to each structural child of the result.
///
/// See [`Types::format`] for the contract. Named references are not followed:
/// their declaration body is mapped by the declaration walk.
///
/// `dt` is the node as it was given: it supplies the children and the path
/// segments. `node` is what the formatter returned for it, or `dt` itself when
/// the formatter left it unchanged. Only a child that actually changes unfreezes
/// it, so a format that leaves a subtree alone never clones it.
fn format_datatype<'a>(
    dt: &'a DataType,
    types: &Types,
    format: &dyn Format,
    path: &mut FormatPath<'a>,
) -> Result<Cow<'a, DataType>, FormatError> {
    if matches!(dt, DataType::Generic(_)) {
        return Ok(Cow::Borrowed(dt));
    }

    let node = match format.map_type(types, dt) {
        // A node that differs from its input is the formatter's result; it owns
        // the subtree inside it, so the result is not formatted a second time.
        // A borrowed replacement counts here too, not only an owned one.
        Ok(Cow::Owned(node)) if node != *dt => return Ok(Cow::Owned(node)),
        Ok(Cow::Borrowed(node)) if !std::ptr::eq(node, dt) && *node != *dt => {
            return Ok(Cow::Owned(node.clone()));
        }
        // The formatter left the node unchanged (borrowed the input, or returned
        // an equal clone), so descend into its children and rebuild only the
        // parts that a child formatter rewrites. An equal clone is dropped
        // rather than carried: keeping it would make every parent look changed.
        Ok(Cow::Owned(_) | Cow::Borrowed(_)) => Cow::Borrowed(dt),
        // The path is only complete while the recursion is unwinding, so a
        // failure is annotated here rather than at the top of the walk.
        Err(err) => return Err(crate::format::with_context(path.join(), err)),
    };

    format_children(dt, node, types, format, path)
}

/// Formats the children of `dt` into `node`, unfreezing it only if one changes.
fn format_children<'a>(
    dt: &'a DataType,
    mut node: Cow<'a, DataType>,
    types: &Types,
    format: &dyn Format,
    path: &mut FormatPath<'a>,
) -> Result<Cow<'a, DataType>, FormatError> {
    match dt {
        DataType::Primitive(_) | DataType::Generic(_) => {}
        DataType::List(original) => {
            let ty = path.with(Segment::Static("<list_item>"), |path| {
                format_datatype(&original.ty, types, format, path)
            })?;
            if let Cow::Owned(ty) = ty
                && let DataType::List(list) = node.to_mut()
            {
                *list.ty = ty;
            }
        }
        DataType::Map(original) => {
            let key = path.with(Segment::Static("<map_key>"), |path| {
                format_datatype(original.key_ty(), types, format, path)
            })?;
            let value = path.with(Segment::Static("<map_value>"), |path| {
                format_datatype(original.value_ty(), types, format, path)
            })?;
            if matches!((&key, &value), (Cow::Borrowed(_), Cow::Borrowed(_))) {
                return Ok(node);
            }
            if let DataType::Map(map) = node.to_mut() {
                map.set_key_ty(key.into_owned());
                map.set_value_ty(value.into_owned());
            }
        }
        DataType::Nullable(original) => {
            let inner = format_datatype(original, types, format, path)?;
            if let Cow::Owned(inner) = inner
                && let DataType::Nullable(slot) = node.to_mut()
            {
                **slot = inner;
            }
        }
        DataType::Tuple(original) => {
            let mut changes = Vec::new();
            for (index, element) in original.elements.iter().enumerate() {
                if let Cow::Owned(element) = path.with(Segment::Index(index), |path| {
                    format_datatype(element, types, format, path)
                })? {
                    changes.push((index, element));
                }
            }
            if !changes.is_empty()
                && let DataType::Tuple(tuple) = node.to_mut()
            {
                for (index, element) in changes {
                    if let Some(slot) = tuple.elements.get_mut(index) {
                        *slot = element;
                    }
                }
            }
        }
        DataType::Intersection(original) => {
            let mut changes = Vec::new();
            for (index, part) in original.iter().enumerate() {
                if let Cow::Owned(part) = format_datatype(part, types, format, path)? {
                    changes.push((index, part));
                }
            }
            if !changes.is_empty()
                && let DataType::Intersection(parts) = node.to_mut()
            {
                for (index, part) in changes {
                    if let Some(slot) = parts.get_mut(index) {
                        *slot = part;
                    }
                }
            }
        }
        DataType::Struct(original) => {
            let changes = format_fields(&original.fields, types, format, path)?;
            if !changes.is_empty()
                && let DataType::Struct(strct) = node.to_mut()
            {
                apply_field_changes(&mut strct.fields, changes);
            }
        }
        DataType::Enum(original) => {
            let mut changes = Vec::new();
            for (index, (name, variant)) in original.variants.iter().enumerate() {
                let fields = path.with(Segment::Name(name.as_ref()), |path| {
                    format_fields(&variant.fields, types, format, path)
                })?;
                if !fields.is_empty() {
                    changes.push((index, fields));
                }
            }
            if !changes.is_empty()
                && let DataType::Enum(enm) = node.to_mut()
            {
                for (index, fields) in changes {
                    if let Some((_, variant)) = enm.variants.get_mut(index) {
                        apply_field_changes(&mut variant.fields, fields);
                    }
                }
            }
        }
        DataType::Reference(Reference::Named(original)) => match &original.inner {
            NamedReferenceType::Inline { dt: original } => {
                let inline = format_datatype(original, types, format, path)?;
                if let Cow::Owned(inline) = inline
                    && let DataType::Reference(Reference::Named(reference)) = node.to_mut()
                    && let NamedReferenceType::Inline { dt } = &mut reference.inner
                {
                    **dt = inline;
                }
            }
            NamedReferenceType::Reference { generics: original } => {
                let mut changes = Vec::new();
                for (index, (_, ty)) in original.iter().enumerate() {
                    if let Cow::Owned(ty) = format_datatype(ty, types, format, path)? {
                        changes.push((index, ty));
                    }
                }
                if !changes.is_empty()
                    && let DataType::Reference(Reference::Named(reference)) = node.to_mut()
                    && let NamedReferenceType::Reference { generics } = &mut reference.inner
                {
                    for (index, ty) in changes {
                        if let Some((_, slot)) = generics.get_mut(index) {
                            *slot = ty;
                        }
                    }
                }
            }
            NamedReferenceType::Recursive(_) => {}
        },
        DataType::Reference(Reference::Opaque(_)) => {}
    }

    Ok(node)
}

/// Formats every field type in `fields`, returning the changed ones by index.
///
/// An empty result means the formatter left all of them unchanged, so the caller
/// can keep borrowing the node instead of cloning it.
fn format_fields<'a>(
    fields: &'a Fields,
    types: &Types,
    format: &dyn Format,
    path: &mut FormatPath<'a>,
) -> Result<Vec<(usize, DataType)>, FormatError> {
    let mut changes = Vec::new();
    match fields {
        Fields::Unit => {}
        Fields::Unnamed(fields) => {
            for (index, field) in fields.fields.iter().enumerate() {
                let Some(ty) = field.ty.as_ref() else {
                    continue;
                };
                if let Cow::Owned(ty) = path.with(Segment::Index(index), |path| {
                    format_datatype(ty, types, format, path)
                })? {
                    changes.push((index, ty));
                }
            }
        }
        Fields::Named(fields) => {
            for (index, (name, field)) in fields.fields.iter().enumerate() {
                let Some(ty) = field.ty.as_ref() else {
                    continue;
                };
                if let Cow::Owned(ty) = path.with(Segment::Name(name.as_ref()), |path| {
                    format_datatype(ty, types, format, path)
                })? {
                    changes.push((index, ty));
                }
            }
        }
    }
    Ok(changes)
}

/// Writes the field types [`format_fields`] changed into `fields`.
fn apply_field_changes(fields: &mut Fields, changes: Vec<(usize, DataType)>) {
    match fields {
        Fields::Unit => {}
        Fields::Unnamed(fields) => {
            for (index, ty) in changes {
                if let Some(field) = fields.fields.get_mut(index) {
                    field.ty = Some(ty);
                }
            }
        }
        Fields::Named(fields) => {
            for (index, ty) in changes {
                if let Some((_, field)) = fields.fields.get_mut(index) {
                    field.ty = Some(ty);
                }
            }
        }
    }
}
/// The declaration a formatted datatype belongs to, for error messages.
enum PathRoot<'a> {
    /// A named declaration's body, joined as `module::Type`.
    Named(&'a NamedDataType),
    /// A root that is not a named reference, joined as `root type #N`.
    Index(usize),
    /// A generic's default, joined as `module::Type<T> default`.
    GenericDefault(&'a NamedDataType, &'a str),
}

/// Location within the datatype currently being formatted, for error messages.
///
/// Segments are pushed and popped on a single stack as the recursion descends
/// and borrow the names they report, so no string is built per node: the path
/// is joined only when a format fails.
struct FormatPath<'a> {
    root: PathRoot<'a>,
    segments: Vec<Segment<'a>>,
}

enum Segment<'a> {
    Static(&'static str),
    Index(usize),
    Name(&'a str),
}

impl<'a> FormatPath<'a> {
    fn new(root: PathRoot<'a>) -> Self {
        Self {
            root,
            segments: Vec::new(),
        }
    }

    /// Points the path at a new root, keeping the segment stack allocated.
    ///
    /// The stack is empty between use sites because [`FormatPath::with`] pops
    /// every segment it pushes, so the buffer a previous declaration grew is
    /// reused instead of being allocated per declaration.
    fn reset(&mut self, root: PathRoot<'a>) {
        debug_assert!(self.segments.is_empty(), "a use site left segments behind");
        self.root = root;
    }

    /// Runs `f` with `segment` appended to the path.
    fn with<T>(&mut self, segment: Segment<'a>, f: impl FnOnce(&mut Self) -> T) -> T {
        self.segments.push(segment);
        let out = f(self);
        self.segments.pop();
        out
    }

    /// Builds the path only when it has to be reported.
    fn join(&self) -> String {
        let mut out = match &self.root {
            PathRoot::Named(ndt) => datatype::named_type_path(ndt).into_owned(),
            PathRoot::Index(index) => format!("root type #{index}"),
            PathRoot::GenericDefault(ndt, generic) => {
                format!("{}<{generic}> default", datatype::named_type_path(ndt))
            }
        };
        for segment in &self.segments {
            out.push('.');
            match segment {
                Segment::Static(segment) => out.push_str(segment),
                Segment::Name(name) => out.push_str(name),
                Segment::Index(index) => {
                    use std::fmt::Write;
                    let _ = write!(out, "{index}");
                }
            }
        }
        out
    }
}

struct UnsortedIter<'a> {
    iter: hash_map::Iter<'a, NamedId, Slot>,
    count: usize,
}

impl<'a> Iterator for UnsortedIter<'a> {
    type Item = &'a NamedDataType;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.find_map(|(_, slot)| slot.ndt()).inspect(|_| {
            self.count -= 1;
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.count, Some(self.count))
    }
}

impl ExactSizeIterator for UnsortedIter<'_> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datatype::{Generic, Primitive};

    fn u32_slot() -> GenericSubstitutionSlot {
        GenericSubstitutionSlot::Generic {
            name: std::any::type_name::<u32>(),
            generic: Generic::new("T".into()),
        }
    }

    #[test]
    fn empty_substitution_scope_still_hides_enclosing_scope() {
        let mut types = Types::default();

        // An empty scope is a barrier: a parameter of the enclosing scope must
        // not leak into a nested declaration that does not mention it.
        types.with_generic_substitution(&[u32_slot()], |types| {
            assert_eq!(
                types.with_generic_substitution(&[], |types| types.define::<u32>()),
                DataType::Primitive(Primitive::u32)
            );
        });

        // A nested scope that does hold the parameter still substitutes.
        types.with_generic_substitution(&[u32_slot()], |types| {
            assert_eq!(
                types.with_generic_substitution(&[u32_slot()], |types| types.define::<u32>()),
                DataType::Generic(Generic::new("T".into()))
            );
        });

        // Outside any scope the parameter resolves concretely again.
        assert_eq!(types.define::<u32>(), DataType::Primitive(Primitive::u32));
    }

    #[test]
    fn inline_frames_share_storage_and_release_lifo() {
        let mut types = Types::default();
        let outer = NamedId::Key("test::Outer");
        let inner = NamedId::Key("test::Inner");
        let arguments = [(
            Generic::new("T".into()),
            DataType::Primitive(Primitive::u32),
        )];

        types.push_inline_frame(outer.clone(), &["u32"], Some(arguments.to_vec()));

        // A use site is identified by its identity and its concrete arguments,
        // so a different instantiation of the same type is not a cycle.
        assert_eq!(
            types.inline_cycle_start(&outer, &["u32"], &arguments),
            Some(0)
        );
        assert_eq!(
            types.inline_cycle_start(&outer, &["alloc::string::String"], &arguments),
            None
        );

        types.push_inline_frame(inner.clone(), &["u32"], Some(arguments.to_vec()));
        assert_eq!(
            types.inline_cycle_start(&inner, &["u32"], &arguments),
            Some(1)
        );

        types.pop_inline_frame();
        types.pop_inline_frame();

        // The frames, and the identities they own, are released LIFO.
        assert!(types.stack.is_empty());
        assert!(types.stack_identities.is_empty());
        assert_eq!(types.inline_cycle_start(&outer, &["u32"], &arguments), None);
    }

    fn primitive(_: &mut Types) -> DataType {
        DataType::Primitive(Primitive::i32)
    }

    struct MarkerA;
    struct MarkerB;

    /// Every `impl Type` gets its own identity, so two declarations with the
    /// same name do not merge.
    #[test]
    fn distinct_impls_are_distinct_declarations() {
        let mut types = Types::default();
        types.define_named(
            TypeId::of::<MarkerA>(),
            "crate::A",
            None,
            "A",
            "crate",
            "",
            None,
            None,
            primitive,
        );
        types.define_named(
            TypeId::of::<MarkerB>(),
            "crate::A",
            None,
            "A",
            "crate",
            "",
            None,
            None,
            primitive,
        );

        assert_eq!(types.named_len(), 2);
    }

    /// A placeholder belongs to the collection that is building it and is
    /// never imported by `extend`.
    #[test]
    fn extend_does_not_import_a_placeholder() {
        let mut other = Types::default();
        other.types.insert(
            NamedId::Key("test::placeholder"),
            Slot::Building {
                version: 0,
                fallback: None,
            },
        );

        let mut types = Types::default();
        types.extend(&other);
        assert!(types.types.is_empty());

        // A later registration still builds instead of reusing a placeholder.
        types.define_named(
            TypeId::of::<()>(),
            "test::placeholder",
            Some(("test::placeholder", 0)),
            "A",
            "crate",
            "",
            None,
            None,
            primitive,
        );
        assert_eq!(types.named_len(), 1);
    }

    /// Re-registering one implementation (every instantiation of a generic type)
    /// reuses the declaration.
    #[test]
    fn re_registering_the_same_impl_is_allowed() {
        let mut types = Types::default();
        types.define_named(
            TypeId::of::<MarkerA>(),
            "crate::A",
            None,
            "A",
            "crate",
            "",
            None,
            None,
            primitive,
        );
        types.define_named(
            TypeId::of::<MarkerA>(),
            "crate::A",
            None,
            "A",
            "crate",
            "",
            None,
            None,
            primitive,
        );

        assert_eq!(types.named_len(), 1);
    }

    /// The highest keyed version provides the declaration, regardless of
    /// registration order.
    #[test]
    fn keyed_version_replaces_a_completed_declaration() {
        let mut types = Types::default();
        let define = |types: &mut Types, version| {
            types.define_named(
                TypeId::of::<()>(),
                "crate::A",
                Some(("crate::A", version)),
                "A",
                "crate",
                "",
                None,
                None,
                primitive,
            );
        };

        define(&mut types, 1);
        define(&mut types, 2);
        assert_eq!(types.named_len(), 1);
        assert_eq!(types.iter_sorted().next().unwrap().name, "A");

        define(&mut types, 1);
        assert_eq!(types.named_len(), 1);
    }
}
