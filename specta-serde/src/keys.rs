//! The top-level keys serde accepts when it deserializes a struct.

use std::fmt;

use specta::{
    Types,
    datatype::{DataType, Enum, Fields, NamedReference, NamedReferenceType, Reference, Struct},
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
    /// flattened structs in place of the field that flattens them.
    pub keys: Vec<DeserializeKey>,
    /// Why the struct may read keys beyond [`keys`](Self::keys). Empty when
    /// `keys` is exactly what serde reads.
    pub open: Vec<OpenReason>,
    /// Whether the struct rejects keys it does not read, through
    /// `#[serde(deny_unknown_fields)]`.
    pub deny_unknown_fields: bool,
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
    /// A `#[specta(type = ...)]` override hides the shape serde deserializes.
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
    /// A flattened field whose type the graph does not resolve to a struct.
    FlattenedHidden {
        /// The flattened fields that lead to it.
        through: Vec<String>,
    },
    /// A flattened struct with `#[serde(deny_unknown_fields)]`, which serde
    /// hands every key its parent does not read.
    DenyUnknownFieldsInFlatten {
        /// The flattened fields that lead to the struct.
        through: Vec<String>,
    },
}

impl fmt::Display for OpenReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, through) = match self {
            Self::NotNamedStruct => return f.write_str("not a struct with named fields"),
            Self::TypeOverride { through } => ("a `#[specta(type = ...)]` override", through),
            Self::FlattenedMap { through } => ("a flattened map", through),
            Self::FlattenedEnum { through } => ("a flattened enum", through),
            Self::FlattenedHidden { through } => ("a flattened field of unknown shape", through),
            Self::DenyUnknownFieldsInFlatten { through } => {
                ("a flattened struct with `deny_unknown_fields`", through)
            }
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
    };
    walker.walk(dt, &[], false, true)?;
    Ok(walker.out)
}

struct Walker<'a> {
    types: &'a Types,
    visits: FlattenedAliasVisits,
    out: DeserializeKeys,
}

type Identity = (NamedReference, Vec<DataType>);

impl Walker<'_> {
    /// Follows `ty` to the struct serde deserializes and lists its keys.
    ///
    /// `root` is true for the type the caller asked about and false for a
    /// flattened field's type, which decides how a shape that is not a
    /// struct is reported.
    fn walk(
        &mut self,
        ty: &DataType,
        through: &[String],
        optional: bool,
        root: bool,
    ) -> Result<(), Error> {
        let mut entered = Vec::new();
        let result = self.walk_entered(ty, through, optional, root, &mut entered);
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
        entered: &mut Vec<Identity>,
    ) -> Result<(), Error> {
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
                    if let NamedReferenceType::Inline { dt, .. } = &reference.inner {
                        current = (**dt).clone();
                        continue;
                    }
                    let Some(ndt) = self.types.get(&reference) else {
                        self.open_hidden(through, root);
                        return Ok(());
                    };
                    if ndt.attributes.contains_key("specta:type_override") {
                        self.out.open.push(OpenReason::TypeOverride {
                            through: through.to_vec(),
                        });
                        return Ok(());
                    }
                    let Some(body) = ndt.ty.as_ref() else {
                        self.open_hidden(through, root);
                        return Ok(());
                    };
                    let generics = named_reference_generics(&reference);
                    let identity: Identity = (
                        declaration_key(&reference),
                        generics.iter().map(|(_, ty)| ty.clone()).collect(),
                    );
                    if !self.visits.enter(identity.clone()) {
                        // A cycle through flatten adds no keys serde could read.
                        return Ok(());
                    }
                    entered.push(identity);
                    let mut body = body.clone();
                    substitute_generics(&mut body, generics);
                    current = body;
                }
                DataType::Struct(strct) => {
                    let attrs = SerdeContainerAttrs::from_attributes(&strct.attributes)?;
                    if attrs.as_ref().is_some_and(|attrs| attrs.transparent) {
                        let Some(inner) = sole_live_field(&strct)? else {
                            self.open_hidden(through, root);
                            return Ok(());
                        };
                        current = inner;
                        continue;
                    }
                    match &strct.fields {
                        Fields::Named(_) => {}
                        // A newtype struct flattened into its parent hands the
                        // parent's leftover keys to its inner type.
                        Fields::Unnamed(_) if !root => {
                            let Some(inner) = sole_live_field(&strct)? else {
                                self.open_hidden(through, root);
                                return Ok(());
                            };
                            current = inner;
                            continue;
                        }
                        Fields::Unnamed(_) | Fields::Unit => {
                            self.open_hidden(through, root);
                            return Ok(());
                        }
                    }
                    let deny = attrs
                        .as_ref()
                        .is_some_and(|attrs| attrs.deny_unknown_fields);
                    if root {
                        self.out.deny_unknown_fields = deny;
                    } else if deny {
                        self.out.open.push(OpenReason::DenyUnknownFieldsInFlatten {
                            through: through.to_vec(),
                        });
                    }
                    let container_default = attrs.as_ref().is_some_and(|attrs| attrs.default);
                    return self.fields(&strct, container_default, through, optional);
                }
                DataType::Nullable(inner) if !root => {
                    optional = true;
                    current = *inner;
                }
                DataType::Map(_) if !root => {
                    self.out.open.push(OpenReason::FlattenedMap {
                        through: through.to_vec(),
                    });
                    return Ok(());
                }
                DataType::Enum(_) if !root => {
                    self.out.open.push(OpenReason::FlattenedEnum {
                        through: through.to_vec(),
                    });
                    return Ok(());
                }
                _ => {
                    self.open_hidden(through, root);
                    return Ok(());
                }
            }
        }
    }

    fn fields(
        &mut self,
        strct: &Struct,
        container_default: bool,
        through: &[String],
        all_optional: bool,
    ) -> Result<(), Error> {
        let Fields::Named(named) = &strct.fields else {
            return Ok(());
        };
        let rule =
            container_rename_all_rule(&strct.attributes, MODE, "struct rename_all", "<struct>")?;
        for (name, field) in &named.fields {
            if should_skip_field_for_mode(field, MODE)? {
                continue;
            }
            let attrs = SerdeFieldAttrs::from_attributes(&field.attributes)?;
            let overridden = field.attributes.contains_key("specta:type_override");
            if attrs.as_ref().is_some_and(|attrs| attrs.flatten) {
                let mut path = through.to_vec();
                path.push(name.to_string());
                if overridden {
                    self.out
                        .open
                        .push(OpenReason::TypeOverride { through: path });
                    continue;
                }
                let Some(ty) = &field.ty else {
                    self.out
                        .open
                        .push(OpenReason::FlattenedHidden { through: path });
                    continue;
                };
                let defaulted = SerdeFieldAttrs::defaults_on_deserialize(&field.attributes);
                self.walk(ty, &path, all_optional || defaulted, false)?;
                continue;
            }

            let codec = attrs
                .as_ref()
                .is_some_and(|attrs| attrs.has_deserialize_with || attrs.has_with);
            // `field.optional` is `#[specta(optional)]`, which serde ignores.
            let optional = all_optional
                || container_default
                || SerdeFieldAttrs::defaults_on_deserialize(&field.attributes)
                || (field.attributes.contains_key("specta:nullable") && !codec);
            let value = match &field.ty {
                Some(ty) if !codec && !overridden => self.classify(ty),
                _ => ValueKind::Other,
            };
            self.out.keys.push(DeserializeKey {
                name: phase_field_key(name, attrs.as_ref(), rule, MODE)?.into_owned(),
                aliases: attrs.map(|attrs| attrs.aliases).unwrap_or_default(),
                optional,
                value,
                ty: field.ty.clone(),
                through: through.to_vec(),
            });
        }
        Ok(())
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
            DataType::List(_) => ValueKind::Sequence,
            DataType::Enum(enm) if unit_only_external(enm) => ValueKind::Single,
            DataType::Struct(strct)
                if SerdeContainerAttrs::from_attributes(&strct.attributes)
                    .ok()
                    .flatten()
                    .is_some_and(|attrs| attrs.transparent) =>
            {
                match sole_live_field(strct) {
                    Ok(Some(inner)) => self.classify_inner(&inner, seen),
                    _ => ValueKind::Other,
                }
            }
            DataType::Reference(Reference::Named(reference)) => {
                if let NamedReferenceType::Inline { dt, .. } = &reference.inner {
                    return self.classify_inner(dt, seen);
                }
                let key = declaration_key(reference);
                if seen.contains(&key) {
                    return ValueKind::Other;
                }
                let Some(ndt) = self.types.get(reference) else {
                    return ValueKind::Other;
                };
                // The override body isn't the shape the type's own impl reads.
                if ndt.attributes.contains_key("specta:type_override") {
                    return ValueKind::Other;
                }
                let Some(body) = ndt.ty.as_ref() else {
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

/// The type of the one field serde reads from a transparent or newtype struct.
fn sole_live_field(strct: &Struct) -> Result<Option<DataType>, Error> {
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
        [field] => field.ty.clone(),
        _ => None,
    })
}

/// Whether serde reads `enm` from a bare string: an externally tagged enum
/// whose variants that serde reads all carry no data.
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
        variant.skip
            || skip_deserializing
            || (matches!(variant.fields, Fields::Unit)
                && !SerdeVariantAttrs::is_untagged(&variant.attributes))
    })
}
