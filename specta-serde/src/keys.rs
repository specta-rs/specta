//! The top-level keys serde accepts when it deserializes a struct.

use std::fmt;

use specta::{
    Types,
    datatype::{
        Attributes, DataType, Enum, Field, Fields, NamedFields, NamedReference, NamedReferenceType,
        Reference, Struct,
    },
};

use crate::{
    Error, FlattenedAliasVisits, PhaseRewrite, container_rename_all_rule,
    conversion_datatype_for_mode, declaration_key, named_reference_generics,
    parser::{SerdeContainerAttrs, SerdeFieldAttrs, SerdeVariantAttrs},
    phase_field_key,
    repr::EnumRepr,
    resolve_phased_type, should_skip_field_for_mode, strip_nullable, substitute_generics,
};

const MODE: PhaseRewrite = PhaseRewrite::Deserialize;

/// The keys serde reads at the top level of a struct, as [`deserialize_keys`]
/// found them.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DeserializeKeys {
    /// Every key the struct reads, in declaration order, with the keys of
    /// flattened structs in place of the field that flattens them. A spelling
    /// serde never matches for the key, because an enclosing struct reads it
    /// first or a struct denying unknown fields rejects it, is left out; a key
    /// left with no spelling moves to [`shadowed`](Self::shadowed) or
    /// [`rejected`](Self::rejected).
    pub keys: Vec<DeserializeKey>,
    /// Why the struct may read keys beyond [`keys`](Self::keys). Empty when
    /// `keys` is exactly what serde reads.
    pub open: Vec<OpenReason>,
    /// Whether a key the struct does not read can change the result, so a
    /// consumer must not drop one.
    ///
    /// serde rejects such input outright, except behind a flattened `Option`,
    /// where the rejection makes that field `None` instead.
    ///
    /// This is the struct's own `#[serde(deny_unknown_fields)]`, or the same
    /// attribute on a flattened struct that flattens in turn: serde reads that
    /// one as a map, so it sees every key left over and rejects the ones it
    /// does not read. On a flattened struct that doesn't flatten, the attribute
    /// has no effect, because serde only hands it its own fields.
    pub deny_unknown_fields: bool,
    /// Keys a flattened struct declares that serde never hands it, because an
    /// enclosing struct's own field, or a plain struct flattened before it,
    /// reads every spelling first. Such a key is missing whenever that reader
    /// deserializes, so a required one means the struct never does, unless the
    /// reader is a plain struct behind a flattened `Option` that fails on an
    /// earlier key and leaves the rest.
    pub shadowed: Vec<DeserializeKey>,
    /// Keys a flattened struct declares that a struct denying unknown fields
    /// sees before anything takes them, and rejects. Such a key fails
    /// deserialization on every input that has it, so a required one means the
    /// struct never deserializes.
    ///
    /// serde reads a struct that flattens as a map, and only a plain flattened
    /// struct takes the keys it reads out of that map. So with
    /// `#[serde(deny_unknown_fields)]` on such a struct, it rejects the keys
    /// of a struct that flattens in turn, which only borrows them, and those of
    /// a sibling flattened after it. A rejection behind a flattened `Option`
    /// only makes that field `None`, so the key stays in [`keys`](Self::keys).
    ///
    /// The keys of a plain struct behind a flattened `Option` count as taken,
    /// but one that fails on an earlier key leaves the rest in the buffer, so
    /// such a struct rejects them and the input fails even though the
    /// `Option` would have become `None`.
    pub rejected: Vec<DeserializeKey>,
}

/// One key serde reads, with the other spellings it accepts for it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DeserializeKey {
    /// The key after `rename` and `rename_all`, or the first alias serde
    /// still matches when it never matches that spelling here.
    pub name: String,
    /// The `#[serde(alias = ...)]` spellings, which serde never renames.
    pub aliases: Vec<String>,
    /// Whether serde accepts input without the key.
    ///
    /// Under a `#[specta(type = ...)]` override, the field counts as an
    /// `Option` only when it is declared as `Option<..>` by name, not through
    /// a type alias, since the derive reads that from the syntax.
    pub optional: bool,
    /// How many values the key takes.
    pub value: ValueKind,
    /// The field's exported datatype, which a `#[specta(type = ...)]`
    /// override replaces, or `None` for a field Specta skips but serde reads,
    /// such as one marked `#[specta(skip)]`.
    pub ty: Option<DataType>,
    /// The Rust names of the flattened fields that lead to the key, outermost
    /// first. Empty for a key the struct declares itself.
    pub through: Vec<String>,
}

/// How many values a key takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueKind {
    /// One scalar value: a primitive, an `Option` of one, a unit-only enum,
    /// or a transparent or newtype wrapper of these.
    Single,
    /// A list, which a format such as `serde_html_form` fills from a repeated
    /// key.
    Sequence,
    /// Anything else, including fields with a custom codec or a type override
    /// other than a field's own [`Phased`](crate::Phased) one, whose wire
    /// shape the type graph does not show.
    Other,
}

/// Why a struct may read keys [`deserialize_keys`] could not list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OpenReason {
    /// The type is not a struct with named fields.
    NotNamedStruct,
    /// A `#[specta(type = ...)]` override, or a `#[specta(transparent)]` that
    /// serde doesn't share, hides the shape serde deserializes.
    TypeOverride {
        /// The flattened fields that lead to the override.
        through: Vec<String>,
    },
    /// A flattened map reads every key the struct does not.
    FlattenedMap {
        /// The flattened fields that lead to the map.
        through: Vec<String>,
    },
    /// A flattened enum reads keys that depend on the variant.
    FlattenedEnum {
        /// The flattened fields that lead to the enum.
        through: Vec<String>,
    },
    /// A flattened field whose type the graph does not resolve to a struct,
    /// whose `deserialize_with` or `with` codec decides what it reads, or
    /// that re-enters a flattened declaration with generics containing the
    /// earlier ones, which the walk stops following as it may not end.
    FlattenedHidden {
        /// The flattened fields that lead to it.
        through: Vec<String>,
    },
}

impl fmt::Display for OpenReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, through) = match self {
            Self::NotNamedStruct => return f.write_str("not a struct with named fields"),
            Self::TypeOverride { through } => (
                "a `#[specta(type = ...)]` or `#[specta(transparent)]` override",
                through,
            ),
            Self::FlattenedMap { through } => ("a flattened map", through),
            Self::FlattenedEnum { through } => ("a flattened enum", through),
            Self::FlattenedHidden { through } => ("a flattened field of unknown shape", through),
        };
        if through.is_empty() {
            f.write_str(what)
        } else {
            write!(f, "{what} at `{}`", through.join("."))
        }
    }
}

/// Lists the top-level keys serde accepts when it deserializes `dt`.
///
/// `dt` is a datatype from `types`, normally the one [`Type::definition`]
/// returned for a struct, and `types` is the raw collection, not one a
/// [`Format`](specta::Format) has rewritten. The walk follows serde's
/// deserialize side: `rename`, `rename_all` and `alias`, `skip_deserializing`,
/// `default`, `flatten` (whose structs' keys are listed in place), `from` and
/// `try_from` conversions, `transparent`, and [`Phased`](crate::Phased)
/// types. A field's `#[specta(type = Phased<..>)]` override gives its shape,
/// but whether it is an `Option`, and so whether its key may be missing, still
/// comes from the field's real type. Any other override, including a `Phased`
/// one on a container or nested in another type, is reported rather than
/// followed.
///
/// Anything the walk cannot resolve is reported in
/// [`DeserializeKeys::open`] rather than guessed at, so an empty `open` means
/// the listed keys are all the struct reads. It returns an error only for
/// malformed serde attributes.
///
/// [`Type::definition`]: specta::Type::definition
pub fn deserialize_keys(types: &Types, dt: &DataType) -> Result<DeserializeKeys, Error> {
    let mut walker = Walker {
        types,
        visits: FlattenedAliasVisits::default(),
        out: DeserializeKeys::default(),
        deniers: Vec::new(),
    };
    walker.walk(dt, &[], false, true, &[])?;
    let mut out = walker.out;
    // A key is rejected once a struct denying unknown fields sees a spelling
    // of it that it neither reads nor has taken by a plain flattened struct.
    for accepted in &walker.deniers {
        let mut kept = Vec::with_capacity(out.keys.len());
        for mut key in out.keys {
            if restrict(&mut key, |spelling| accepted.contains(spelling)) {
                kept.push(key);
            } else {
                out.rejected.push(key);
            }
        }
        out.keys = kept;
    }
    Ok(out)
}

/// The attribute the derive writes on a declaration or field whose datatype a
/// `#[specta(type = ...)]` override replaced, or on a `#[specta(transparent)]`
/// declaration whose exported newtype isn't the struct serde reads.
const TYPE_OVERRIDE: &str = "specta:type_override";

struct Walker<'a> {
    types: &'a Types,
    visits: FlattenedAliasVisits,
    out: DeserializeKeys,
    /// For each struct whose `deny_unknown_fields` fails deserialization
    /// outright, the spellings that never reach it or that it accepts. Any
    /// other spelling serde hands it and it rejects.
    deniers: Vec<Vec<String>>,
}

type Identity = (NamedReference, Vec<DataType>);

/// A field of the struct being walked, in declaration order.
enum Entry<'a> {
    Key(DeserializeKey),
    Flatten { name: &'a str, field: &'a Field },
}

/// One step of following a type towards the shape serde reads.
enum Step {
    /// Continue with this type: a [`Phased`](crate::Phased) type's deserialize
    /// side, a conversion's source, or an inline reference's body.
    Next(DataType),
    /// A named declaration's body, with the reference's generics substituted.
    Declaration(Identity, DataType),
    /// A `#[specta(type = ...)]` override hides the shape serde reads.
    Override,
    /// A reference whose declaration has no body.
    Unresolved,
    /// None of these, so the caller looks at the shape itself.
    Shape,
}

/// The type serde reads for a field, as far as the graph shows it.
enum FieldType {
    /// The field's type, or the deserialize side of a
    /// [`Phased`](crate::Phased) override, which states its shape. Whether an
    /// overridden field is an `Option` still comes from its declaration, so
    /// such a side loses its own `Option` and `option` records the field's.
    Known { ty: DataType, option: bool },
    /// A `#[specta(type = ...)]` override hides it.
    Override,
    /// A codec decides it, or Specta skips the field.
    Hidden,
}

impl Walker<'_> {
    /// Follows `ty` to the struct serde deserializes and lists its keys.
    ///
    /// `root` is true for the type the caller asked about and false for a
    /// flattened field's type, which decides how a shape that is not a
    /// struct is reported. `claimed` holds the spellings an enclosing struct
    /// reads first, which never reach `ty`.
    ///
    /// Returns whether serde deserializes `ty` as a plain struct, which takes
    /// the keys it reads out of the buffer it shares with later flattened
    /// siblings. A struct that itself flattens is read as a map and only
    /// borrows them.
    fn walk(
        &mut self,
        ty: &DataType,
        through: &[String],
        optional: bool,
        root: bool,
        claimed: &[String],
    ) -> Result<bool, Error> {
        let mut entered = Vec::new();
        let result = self.walk_entered(ty, through, optional, root, claimed, &mut entered);
        for identity in entered.iter().rev() {
            self.visits.exit(identity);
        }
        result
    }

    fn walk_entered(
        &mut self,
        ty: &DataType,
        through: &[String],
        mut optional: bool,
        root: bool,
        claimed: &[String],
        entered: &mut Vec<Identity>,
    ) -> Result<bool, Error> {
        let path = through.join(".");
        let mut current = ty.clone();
        loop {
            match self.step(&current, &path)? {
                Step::Next(next) => {
                    current = next;
                    continue;
                }
                Step::Declaration(identity, body) => {
                    if self.visits.active.contains(&identity) {
                        // A cycle through flatten adds no keys serde could read.
                        return Ok(false);
                    }
                    if !self.visits.enter(identity.clone()) {
                        // A declaration re-entered with generics that contain
                        // the earlier ones looks like unbounded recursion, but
                        // the chain may still end, so its keys are unknown
                        // rather than absent.
                        self.open_hidden(through, root);
                        return Ok(false);
                    }
                    entered.push(identity);
                    current = body;
                    continue;
                }
                Step::Override => {
                    self.open_override(through);
                    return Ok(false);
                }
                Step::Unresolved => {
                    self.open_hidden(through, root);
                    return Ok(false);
                }
                Step::Shape => {}
            }
            match current {
                DataType::Struct(strct) => {
                    let attrs = SerdeContainerAttrs::from_attributes(&strct.attributes)?;
                    let transparent = attrs.as_ref().is_some_and(|attrs| attrs.transparent);
                    // serde reads a newtype struct as its inner type, whether
                    // it is the root or flattened into a parent.
                    if transparent || matches!(strct.fields, Fields::Unnamed(_)) {
                        let field = match wrapped_field(&strct, transparent)? {
                            Some(field) => field_type(field, &path)?,
                            None => FieldType::Hidden,
                        };
                        match field {
                            // A root `Option` isn't a struct serde reads keys
                            // from, as below.
                            FieldType::Known { ty, option } if !(root && option) => {
                                optional |= option;
                                current = ty;
                                continue;
                            }
                            FieldType::Override => self.open_override(through),
                            FieldType::Known { .. } | FieldType::Hidden => {
                                self.open_hidden(through, root)
                            }
                        }
                        return Ok(false);
                    }
                    let Fields::Named(named) = &strct.fields else {
                        self.open_hidden(through, root);
                        return Ok(false);
                    };
                    let container_default = attrs.as_ref().is_some_and(|attrs| attrs.default);
                    let (plain, accepted) = self.fields(
                        named,
                        &strct.attributes,
                        container_default,
                        through,
                        optional,
                        claimed,
                    )?;
                    // A flattened plain struct is only handed its own fields,
                    // so `deny_unknown_fields` there never fires.
                    if attrs.is_some_and(|attrs| attrs.deny_unknown_fields) && (root || !plain) {
                        self.out.deny_unknown_fields = true;
                        // Behind a flattened `Option` the rejection only makes
                        // that field `None`.
                        if !optional {
                            self.deniers.push(accepted);
                        }
                    }
                    return Ok(plain);
                }
                DataType::Nullable(inner) if !root => {
                    optional = true;
                    current = *inner;
                }
                DataType::Map(_) if !root => {
                    self.out.open.push(OpenReason::FlattenedMap {
                        through: through.to_vec(),
                    });
                    return Ok(false);
                }
                DataType::Enum(_) if !root => {
                    self.out.open.push(OpenReason::FlattenedEnum {
                        through: through.to_vec(),
                    });
                    return Ok(false);
                }
                _ => {
                    self.open_hidden(through, root);
                    return Ok(false);
                }
            }
        }
    }

    /// Lists a named struct's keys and returns whether serde reads it as a
    /// plain struct, see [`walk`](Self::walk), with the spellings that never
    /// reach it or that it, or a plain struct it flattens, reads.
    fn fields(
        &mut self,
        named: &NamedFields,
        attributes: &Attributes,
        container_default: bool,
        through: &[String],
        all_optional: bool,
        claimed: &[String],
    ) -> Result<(bool, Vec<String>), Error> {
        let rule = container_rename_all_rule(attributes, MODE, "struct rename_all", "<struct>")?;

        let mut entries = Vec::with_capacity(named.fields.len());
        for (name, field) in &named.fields {
            if should_skip_field_for_mode(field, MODE)? {
                continue;
            }
            let attrs = SerdeFieldAttrs::from_attributes(&field.attributes)?;
            if attrs.as_ref().is_some_and(|attrs| attrs.flatten) {
                // serde ignores `default` on a flattened field: the inner type
                // is always deserialized from the leftover keys, so its own
                // required keys stay required.
                entries.push(Entry::Flatten { name, field });
                continue;
            }

            let path = [through, &[name.to_string()]].concat().join(".");
            // `field.optional` is `#[specta(optional)]`, which serde ignores.
            let optional = all_optional
                || container_default
                || SerdeFieldAttrs::defaults_on_deserialize(&field.attributes)
                || self.field_accepts_missing(field, &mut FlattenedAliasVisits::default());
            let value = match field_type(field, &path)? {
                FieldType::Known { ty, .. } => self.classify(&ty),
                FieldType::Override | FieldType::Hidden => ValueKind::Other,
            };
            entries.push(Entry::Key(DeserializeKey {
                name: phase_field_key(name, attrs.as_ref(), rule, MODE)?.into_owned(),
                aliases: attrs.map(|attrs| attrs.aliases).unwrap_or_default(),
                optional,
                value,
                ty: field.ty.clone(),
                through: through.to_vec(),
            }));
        }

        // serde matches the struct's own fields before any flattened field
        // sees a key, whatever the declaration order, and a plain struct
        // flattened earlier takes its keys before later siblings see them.
        let plain = !entries
            .iter()
            .any(|entry| matches!(entry, Entry::Flatten { .. }));
        let mut unreachable = claimed.to_vec();
        unreachable.extend(entries.iter().flat_map(|entry| match entry {
            Entry::Key(key) => spellings(key).collect(),
            Entry::Flatten { .. } => Vec::new(),
        }));

        for entry in entries {
            match entry {
                Entry::Key(key) => self.push_key(key, claimed),
                Entry::Flatten { name, field } => {
                    let mut path = through.to_vec();
                    path.push(name.to_string());
                    match field_type(field, &path.join("."))? {
                        FieldType::Known { ty, option } => {
                            let start = self.out.keys.len();
                            let takes =
                                self.walk(&ty, &path, all_optional || option, false, &unreachable)?;
                            if takes {
                                unreachable
                                    .extend(self.out.keys[start..].iter().flat_map(spellings));
                            }
                        }
                        FieldType::Override => {
                            self.out
                                .open
                                .push(OpenReason::TypeOverride { through: path });
                        }
                        FieldType::Hidden => {
                            self.out
                                .open
                                .push(OpenReason::FlattenedHidden { through: path });
                        }
                    }
                }
            }
        }
        Ok((plain, unreachable))
    }

    /// Records `key`, less any spelling an enclosing struct reads first.
    fn push_key(&mut self, mut key: DeserializeKey, claimed: &[String]) {
        if restrict(&mut key, |spelling| !claimed.contains(spelling)) {
            self.out.keys.push(key);
        } else {
            self.out.shadowed.push(key);
        }
    }

    fn open_override(&mut self, through: &[String]) {
        self.out.open.push(OpenReason::TypeOverride {
            through: through.to_vec(),
        });
    }

    fn open_hidden(&mut self, through: &[String], root: bool) {
        self.out.open.push(if root {
            OpenReason::NotNamedStruct
        } else {
            OpenReason::FlattenedHidden {
                through: through.to_vec(),
            }
        });
    }

    /// Takes one step from `ty` towards the shape serde reads. `path` names
    /// the field for error messages.
    fn step(&self, ty: &DataType, path: &str) -> Result<Step, Error> {
        if let Some(deserialize) = resolve_phased_type(ty, MODE, path)? {
            return Ok(Step::Next(deserialize));
        }
        if let Some(converted) = conversion_datatype_for_mode(ty, MODE)?
            && converted != *ty
        {
            return Ok(Step::Next(converted));
        }
        let DataType::Reference(Reference::Named(reference)) = ty else {
            return Ok(Step::Shape);
        };
        let ndt = self.types.get(reference);
        // An inline reference carries the override body as well, so check the
        // declaration before following either kind.
        if ndt.is_some_and(|ndt| ndt.attributes.contains_key(TYPE_OVERRIDE)) {
            return Ok(Step::Override);
        }
        if let NamedReferenceType::Inline { dt, .. } = &reference.inner {
            return Ok(Step::Next((**dt).clone()));
        }
        let Some(body) = ndt.and_then(|ndt| ndt.ty.as_ref()) else {
            return Ok(Step::Unresolved);
        };
        let generics = named_reference_generics(reference);
        let identity = (
            declaration_key(reference),
            generics.iter().map(|(_, ty)| ty.clone()).collect(),
        );
        let mut body = body.clone();
        substitute_generics(&mut body, generics);
        Ok(Step::Declaration(identity, body))
    }

    /// Whether serde reads `field` as `None` when its key is missing: serde
    /// answers `deserialize_option` for a missing field with `visit_none`, so
    /// that holds for a field without a codec whose type deserializes through
    /// an `Option`, however it is spelled. The derive also records a field
    /// declared as one, whatever a `#[specta(type = ...)]` override shows.
    fn field_accepts_missing(&self, field: &Field, seen: &mut FlattenedAliasVisits) -> bool {
        !has_codec(field)
            && (field.attributes.contains_key("specta:nullable")
                || (!field.attributes.contains_key(TYPE_OVERRIDE)
                    && field
                        .ty
                        .as_ref()
                        .is_some_and(|ty| self.accepts_missing(ty, seen))))
    }

    /// Whether `ty` deserializes through an `Option`. A newtype struct does
    /// not: it goes through `deserialize_newtype_struct`, which asks for a
    /// value.
    fn accepts_missing(&self, ty: &DataType, seen: &mut FlattenedAliasVisits) -> bool {
        match self.step(ty, "") {
            Ok(Step::Next(next)) => return self.accepts_missing(&next, seen),
            Ok(Step::Declaration(identity, body)) => {
                return within(seen, identity, |seen| self.accepts_missing(&body, seen))
                    .unwrap_or(false);
            }
            Ok(Step::Shape) => {}
            _ => return false,
        }
        match ty {
            DataType::Nullable(_) => true,
            // Only a transparent struct hands the missing field to its inner type.
            DataType::Struct(strct) => {
                let field = match is_serde_transparent(strct) {
                    Ok(true) => sole_live_field(strct).ok().flatten(),
                    _ => None,
                };
                field.is_some_and(|field| self.field_accepts_missing(field, seen))
            }
            _ => false,
        }
    }

    fn classify(&self, ty: &DataType) -> ValueKind {
        self.classify_inner(ty, &mut FlattenedAliasVisits::default())
    }

    fn classify_inner(&self, ty: &DataType, seen: &mut FlattenedAliasVisits) -> ValueKind {
        match self.step(ty, "") {
            Ok(Step::Next(next)) => return self.classify_inner(&next, seen),
            Ok(Step::Declaration(identity, body)) => {
                return within(seen, identity, |seen| self.classify_inner(&body, seen))
                    .unwrap_or(ValueKind::Other);
            }
            Ok(Step::Shape) => {}
            _ => return ValueKind::Other,
        }
        match ty {
            DataType::Primitive(_) => ValueKind::Single,
            DataType::Nullable(inner) => self.classify_inner(inner, seen),
            // serde reads a fixed-size array as a tuple, not a sequence.
            DataType::List(list) if list.length.is_none() => ValueKind::Sequence,
            DataType::Enum(enm) if unit_only_external(enm) => ValueKind::Single,
            DataType::Struct(strct) => {
                let Ok(transparent) = is_serde_transparent(strct) else {
                    return ValueKind::Other;
                };
                let field = wrapped_field(strct, transparent).ok().flatten();
                let kind = match field.map(|field| field_type(field, "")) {
                    Some(Ok(FieldType::Known { ty, .. })) => self.classify_inner(&ty, seen),
                    _ => ValueKind::Other,
                };
                // A newtype goes through `deserialize_newtype_struct`, which a
                // format such as `serde_html_form` fills from one value only.
                match kind {
                    ValueKind::Sequence if !transparent => ValueKind::Other,
                    kind => kind,
                }
            }
            _ => ValueKind::Other,
        }
    }
}

/// Runs `f` inside the declaration `identity`, or returns `None` when that
/// repeats one already entered, or grows its generics, which ends a walk
/// through a recursive type.
fn within<T>(
    seen: &mut FlattenedAliasVisits,
    identity: Identity,
    f: impl FnOnce(&mut FlattenedAliasVisits) -> T,
) -> Option<T> {
    if !seen.enter(identity.clone()) {
        return None;
    }
    let result = f(seen);
    seen.exit(&identity);
    Some(result)
}

/// The type serde reads for `field`. `path` names it for error messages.
fn field_type(field: &Field, path: &str) -> Result<FieldType, Error> {
    let Some(ty) = &field.ty else {
        return Ok(FieldType::Hidden);
    };
    if field.attributes.contains_key(TYPE_OVERRIDE) {
        // A `Phased` override states the deserialize shape, codec or not.
        return Ok(match resolve_phased_type(ty, MODE, path)? {
            Some(deserialize) => FieldType::Known {
                ty: strip_nullable(deserialize).0,
                option: field.attributes.contains_key("specta:nullable"),
            },
            None => FieldType::Override,
        });
    }
    Ok(if has_codec(field) {
        FieldType::Hidden
    } else {
        FieldType::Known {
            ty: ty.clone(),
            option: false,
        }
    })
}

/// Whether the struct is `#[serde(transparent)]`.
fn is_serde_transparent(strct: &Struct) -> Result<bool, Error> {
    Ok(SerdeContainerAttrs::from_attributes(&strct.attributes)?
        .is_some_and(|attrs| attrs.transparent))
}

/// The field serde reads a transparent struct, or a newtype struct, through.
fn wrapped_field(strct: &Struct, transparent: bool) -> Result<Option<&Field>, Error> {
    if transparent {
        sole_live_field(strct)
    } else {
        newtype_field(strct)
    }
}

/// Keeps the spellings of `key` that `keep` accepts and returns true, or
/// leaves the key untouched and returns false when it accepts none.
fn restrict(key: &mut DeserializeKey, keep: impl Fn(&String) -> bool) -> bool {
    if !spellings(key).any(|spelling| keep(&spelling)) {
        return false;
    }
    key.aliases.retain(&keep);
    if !keep(&key.name) {
        key.name = key.aliases.remove(0);
    }
    true
}

/// Every spelling serde matches for `key`.
fn spellings(key: &DeserializeKey) -> impl Iterator<Item = String> + '_ {
    std::iter::once(&key.name).chain(&key.aliases).cloned()
}

/// Whether a `deserialize_with` or `with` codec decides what the field reads.
fn has_codec(field: &Field) -> bool {
    let (_, deserialize_with, with) = SerdeFieldAttrs::codec_flags(&field.attributes);
    deserialize_with || with
}

/// The one field serde reads from a transparent or newtype struct.
fn sole_live_field(strct: &Struct) -> Result<Option<&Field>, Error> {
    let fields: Vec<_> = match &strct.fields {
        Fields::Named(named) => named.fields.iter().map(|(_, field)| field).collect(),
        Fields::Unnamed(unnamed) => unnamed.fields.iter().collect(),
        Fields::Unit => return Ok(None),
    };
    let mut live = Vec::new();
    for field in fields {
        if !should_skip_field_for_mode(field, MODE)? {
            live.push(field);
        }
    }
    Ok(match live.as_slice() {
        [field] => Some(*field),
        _ => None,
    })
}

/// The inner field of a newtype struct. serde reads a newtype through
/// `deserialize_newtype_struct`, which formats forward to the inner value, but
/// only a tuple struct that declares exactly one field is a newtype; with
/// skipped fields it is read as a tuple.
fn newtype_field(strct: &Struct) -> Result<Option<&Field>, Error> {
    match &strct.fields {
        Fields::Unnamed(unnamed) if unnamed.fields.len() == 1 => sole_live_field(strct),
        _ => Ok(None),
    }
}

/// Whether serde reads `enm` from a bare string: an externally tagged enum
/// whose variants that serde reads all carry no data. A variant Specta skips
/// still counts, because serde reads it.
fn unit_only_external(enm: &Enum) -> bool {
    if enm
        .attributes
        .contains_key("specta_serde:enum_repr_rewritten")
        || !matches!(
            EnumRepr::from_attrs(&enm.attributes),
            Ok(EnumRepr::External)
        )
    {
        return false;
    }
    enm.variants.iter().all(|(_, variant)| {
        let (_, skip_deserializing) = SerdeVariantAttrs::skip_flags(&variant.attributes);
        skip_deserializing
            || (matches!(variant.fields, Fields::Unit)
                && !SerdeVariantAttrs::is_untagged(&variant.attributes))
    })
}
