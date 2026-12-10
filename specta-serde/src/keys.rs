//! The top-level keys serde accepts when it deserializes a struct.

use std::fmt;

use specta::{
    Types,
    datatype::{
        DataType, Enum, Field, Fields, NamedReference, NamedReferenceType, Reference, Struct,
    },
};

use crate::{
    Error, FlattenedAliasVisits, PhaseRewrite, container_rename_all_rule,
    conversion_datatype_for_mode, declaration_key, named_reference_generics,
    parser::{SerdeContainerAttrs, SerdeFieldAttrs, SerdeVariantAttrs},
    phase_field_key,
    repr::EnumRepr,
    resolve_phased_type, should_skip_field_for_mode, substitute_generics,
};

const MODE: PhaseRewrite = PhaseRewrite::Deserialize;

/// The keys serde reads at the top level of a struct, as [`deserialize_keys`]
/// found them.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DeserializeKeys {
    /// Every key the struct reads, in declaration order, with the keys of
    /// flattened structs in place of the field that flattens them. A spelling
    /// an enclosing struct reads first is left out; see
    /// [`shadowed`](Self::shadowed).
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
    /// reads every spelling first. Such a key is missing on every input, so a
    /// required one means the struct never deserializes.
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
    pub rejected: Vec<DeserializeKey>,
}

/// One key serde reads, with the other spellings it accepts for it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DeserializeKey {
    /// The key after `rename` and `rename_all`.
    pub name: String,
    /// The `#[serde(alias = ...)]` spellings, which serde never renames.
    pub aliases: Vec<String>,
    /// Whether serde accepts input without the key.
    pub optional: bool,
    /// How many values the key takes.
    pub value: ValueKind,
    /// The field's type, or `None` for a field Specta skips but serde reads,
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
    /// or a transparent wrapper of these.
    Single,
    /// A list, which a format such as `serde_html_form` fills from a repeated
    /// key.
    Sequence,
    /// Anything else, including fields with a custom codec or a type override,
    /// whose wire shape the type graph does not show.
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
    /// whose generics grow on every step of a flatten chain.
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
/// overrides.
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
        let types = self.types;
        let mut current = ty.clone();
        loop {
            if let Some(deserialize) = resolve_phased_type(&current, MODE, &through.join("."))? {
                current = deserialize;
                continue;
            }
            if let Some(converted) = conversion_datatype_for_mode(&current, MODE)?
                && converted != current
            {
                current = converted;
                continue;
            }
            match current {
                DataType::Reference(Reference::Named(reference)) => {
                    let ndt = types.get(&reference);
                    // An inline reference carries the override body as well,
                    // so check the declaration before following either kind.
                    if ndt.is_some_and(|ndt| ndt.attributes.contains_key(TYPE_OVERRIDE)) {
                        self.open_override(through);
                        return Ok(false);
                    }
                    if let NamedReferenceType::Inline { dt, .. } = &reference.inner {
                        current = (**dt).clone();
                        continue;
                    }
                    let Some(body) = ndt.and_then(|ndt| ndt.ty.as_ref()) else {
                        self.open_hidden(through, root);
                        return Ok(false);
                    };
                    let generics = named_reference_generics(&reference);
                    let identity: Identity = (
                        declaration_key(&reference),
                        generics.iter().map(|(_, ty)| ty.clone()).collect(),
                    );
                    if self.visits.active.contains(&identity) {
                        // A cycle through flatten adds no keys serde could read.
                        return Ok(false);
                    }
                    if !self.visits.enter(identity.clone()) {
                        // Generics that grow on every step look like unbounded
                        // recursion, but the chain may still end, so its keys
                        // are unknown rather than absent.
                        self.open_hidden(through, root);
                        return Ok(false);
                    }
                    entered.push(identity);
                    let mut body = body.clone();
                    substitute_generics(&mut body, generics);
                    current = body;
                }
                DataType::Struct(strct) => {
                    let attrs = SerdeContainerAttrs::from_attributes(&strct.attributes)?;
                    let transparent = attrs.as_ref().is_some_and(|attrs| attrs.transparent);
                    // serde reads a newtype struct as its inner type, whether
                    // it is the root or flattened into a parent.
                    if transparent || matches!(strct.fields, Fields::Unnamed(_)) {
                        let field = if transparent {
                            sole_live_field(&strct)?
                        } else {
                            newtype_field(&strct)?
                        };
                        let Some(field) = field else {
                            self.open_hidden(through, root);
                            return Ok(false);
                        };
                        if field.attributes.contains_key(TYPE_OVERRIDE) {
                            self.open_override(through);
                            return Ok(false);
                        }
                        match &field.ty {
                            Some(ty) if !has_codec(field) => {
                                current = ty.clone();
                                continue;
                            }
                            _ => {
                                self.open_hidden(through, root);
                                return Ok(false);
                            }
                        }
                    }
                    if !matches!(strct.fields, Fields::Named(_)) {
                        self.open_hidden(through, root);
                        return Ok(false);
                    }
                    let container_default = attrs.as_ref().is_some_and(|attrs| attrs.default);
                    let (plain, accepted) =
                        self.fields(&strct, container_default, through, optional, claimed)?;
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
        strct: &Struct,
        container_default: bool,
        through: &[String],
        all_optional: bool,
        claimed: &[String],
    ) -> Result<(bool, Vec<String>), Error> {
        let Fields::Named(named) = &strct.fields else {
            return Ok((false, claimed.to_vec()));
        };
        let rule =
            container_rename_all_rule(&strct.attributes, MODE, "struct rename_all", "<struct>")?;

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

            let codec = has_codec(field);
            // The field's own type, when the graph shows the one serde reads.
            let ty = field
                .ty
                .as_ref()
                .filter(|_| !codec && !field.attributes.contains_key(TYPE_OVERRIDE));
            // `field.optional` is `#[specta(optional)]`, which serde ignores. A
            // missing field without a codec is read as `None` by any type that
            // ends in an `Option`, however it is spelled, and the derive also
            // records a field declared as one, whatever the graph shows.
            let optional = all_optional
                || container_default
                || SerdeFieldAttrs::defaults_on_deserialize(&field.attributes)
                || (!codec && field.attributes.contains_key("specta:nullable"))
                || ty.is_some_and(|ty| self.accepts_missing(ty, &mut Vec::new()));
            let value = ty.map_or(ValueKind::Other, |ty| self.classify(ty));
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
                    if field.attributes.contains_key(TYPE_OVERRIDE) {
                        self.out
                            .open
                            .push(OpenReason::TypeOverride { through: path });
                        continue;
                    }
                    let Some(ty) = field.ty.as_ref().filter(|_| !has_codec(field)) else {
                        self.out
                            .open
                            .push(OpenReason::FlattenedHidden { through: path });
                        continue;
                    };
                    let start = self.out.keys.len();
                    let takes = self.walk(ty, &path, all_optional, false, &unreachable)?;
                    if takes {
                        unreachable.extend(self.out.keys[start..].iter().flat_map(spellings));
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

    /// Whether serde reads a missing field of type `ty` as `None`: serde
    /// answers `deserialize_option` for a missing field with `visit_none`, so
    /// that holds for any type that deserializes through an `Option`, but not
    /// through a newtype struct, which asks for a value.
    fn accepts_missing(&self, ty: &DataType, seen: &mut Vec<NamedReference>) -> bool {
        if let Ok(Some(deserialize)) = resolve_phased_type(ty, MODE, "") {
            return self.accepts_missing(&deserialize, seen);
        }
        if let Ok(Some(converted)) = conversion_datatype_for_mode(ty, MODE)
            && converted != *ty
        {
            return self.accepts_missing(&converted, seen);
        }
        match ty {
            DataType::Nullable(_) => true,
            DataType::Struct(strct) => {
                let transparent = SerdeContainerAttrs::from_attributes(&strct.attributes)
                    .ok()
                    .flatten()
                    .is_some_and(|attrs| attrs.transparent);
                match sole_live_field(strct) {
                    Ok(Some(field))
                        if transparent
                            && !field.attributes.contains_key(TYPE_OVERRIDE)
                            && !has_codec(field) =>
                    {
                        field.attributes.contains_key("specta:nullable")
                            || field
                                .ty
                                .as_ref()
                                .is_some_and(|ty| self.accepts_missing(ty, seen))
                    }
                    _ => false,
                }
            }
            DataType::Reference(Reference::Named(reference)) => {
                let ndt = self.types.get(reference);
                if ndt.is_some_and(|ndt| ndt.attributes.contains_key(TYPE_OVERRIDE)) {
                    return false;
                }
                if let NamedReferenceType::Inline { dt, .. } = &reference.inner {
                    return self.accepts_missing(dt, seen);
                }
                let key = declaration_key(reference);
                let Some(body) = ndt.and_then(|ndt| ndt.ty.as_ref()) else {
                    return false;
                };
                if seen.contains(&key) {
                    return false;
                }
                seen.push(key);
                let mut body = body.clone();
                substitute_generics(&mut body, named_reference_generics(reference));
                let accepts = self.accepts_missing(&body, seen);
                seen.pop();
                accepts
            }
            _ => false,
        }
    }

    fn classify(&self, ty: &DataType) -> ValueKind {
        self.classify_inner(ty, &mut Vec::new())
    }

    fn classify_inner(&self, ty: &DataType, seen: &mut Vec<NamedReference>) -> ValueKind {
        if let Ok(Some(deserialize)) = resolve_phased_type(ty, MODE, "") {
            return self.classify_inner(&deserialize, seen);
        }
        if let Ok(Some(converted)) = conversion_datatype_for_mode(ty, MODE)
            && converted != *ty
        {
            return self.classify_inner(&converted, seen);
        }
        match ty {
            DataType::Primitive(_) => ValueKind::Single,
            DataType::Nullable(inner) => self.classify_inner(inner, seen),
            // serde reads a fixed-size array as a tuple, not a sequence.
            DataType::List(list) if list.length.is_none() => ValueKind::Sequence,
            DataType::Enum(enm) if unit_only_external(enm) => ValueKind::Single,
            DataType::Struct(strct) => {
                let transparent = SerdeContainerAttrs::from_attributes(&strct.attributes)
                    .ok()
                    .flatten()
                    .is_some_and(|attrs| attrs.transparent);
                let field = if transparent {
                    sole_live_field(strct)
                } else {
                    newtype_field(strct)
                };
                let kind = match field {
                    Ok(Some(field))
                        if !field.attributes.contains_key(TYPE_OVERRIDE) && !has_codec(field) =>
                    {
                        field
                            .ty
                            .as_ref()
                            .map_or(ValueKind::Other, |ty| self.classify_inner(ty, seen))
                    }
                    _ => ValueKind::Other,
                };
                // A newtype goes through `deserialize_newtype_struct`, which a
                // format such as `serde_html_form` fills from one value only.
                match kind {
                    ValueKind::Sequence if !transparent => ValueKind::Other,
                    kind => kind,
                }
            }
            DataType::Reference(Reference::Named(reference)) => {
                let ndt = self.types.get(reference);
                // The override body isn't the shape the type's own impl reads,
                // and an inline reference carries that body too.
                if ndt.is_some_and(|ndt| ndt.attributes.contains_key(TYPE_OVERRIDE)) {
                    return ValueKind::Other;
                }
                if let NamedReferenceType::Inline { dt, .. } = &reference.inner {
                    return self.classify_inner(dt, seen);
                }
                let key = declaration_key(reference);
                if seen.contains(&key) {
                    return ValueKind::Other;
                }
                let Some(body) = ndt.and_then(|ndt| ndt.ty.as_ref()) else {
                    return ValueKind::Other;
                };
                seen.push(key);
                let mut body = body.clone();
                substitute_generics(&mut body, named_reference_generics(reference));
                let kind = self.classify_inner(&body, seen);
                seen.pop();
                kind
            }
            _ => ValueKind::Other,
        }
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
