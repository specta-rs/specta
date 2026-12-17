use std::{
    any::Any,
    borrow::Cow,
    collections::hash_map::DefaultHasher,
    fmt,
    hash::{Hash, Hasher},
    sync::{Arc, OnceLock},
};

trait DynAttributeValue: Send + Sync {
    fn value_any(&self) -> &dyn Any;
    fn eq_dyn(&self, other: &dyn DynAttributeValue) -> bool;
    fn hash_dyn(&self, state: &mut dyn Hasher);
    fn fmt_dyn(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result;
}

struct NamedAttributeValue<T>(T);

impl<T> DynAttributeValue for NamedAttributeValue<T>
where
    T: Any + Clone + Eq + Hash + fmt::Debug + Send + Sync + 'static,
{
    fn value_any(&self) -> &dyn Any {
        &self.0
    }

    fn eq_dyn(&self, other: &dyn DynAttributeValue) -> bool {
        other
            .value_any()
            .downcast_ref::<T>()
            .is_some_and(|other| self.0 == *other)
    }

    fn hash_dyn(&self, state: &mut dyn Hasher) {
        let mut hasher = DefaultHasher::new();
        self.0.hash(&mut hasher);
        state.write_u64(hasher.finish());
    }

    fn fmt_dyn(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A named map of type-erased metadata attached to datatype nodes.
///
/// `Attributes` is primarily used by advanced consumers that need to inspect
/// metadata recorded on [`DataType`](super::DataType) nodes at runtime. Each
/// entry is stored under a string key and can later be retrieved either as a
/// raw [`Any`] value or by downcasting to the original type.
///
/// Stored values must be owned and implement [`Clone`], [`Eq`], [`Hash`], and
/// [`fmt::Debug`] so attributes remain comparable, hashable, and printable as
/// part of the surrounding datatype graph.
///
// A node carries a handful of entries at most, so the entries live in a vector
// and lookups scan it. That beats hashing the key on every lookup, which
// exporters and formats do many times per node, and cloning copies one
// allocation instead of rebuilding a table.
#[derive(Default, Clone)]
pub struct Attributes(Vec<(Cow<'static, str>, Arc<dyn DynAttributeValue>)>);

impl Attributes {
    fn find(&self, key: &str) -> Option<&Arc<dyn DynAttributeValue>> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value)
    }

    fn insert_value(&mut self, key: Cow<'static, str>, value: Arc<dyn DynAttributeValue>) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some((_, slot)) => *slot = value,
            None => {
                // A container or field carries one or two attributes, and a
                // vector grown by `push` reserves room for four. Growing one
                // entry at a time keeps a typical collection at its exact size;
                // the copies that costs stay small because collections do too.
                self.0.reserve_exact(1);
                self.0.push((key, value));
            }
        }
    }

    /// Returns the number of stored attribute entries.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` when the collection has no entries.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Inserts or replaces an attribute value.
    ///
    /// Values are stored in a type-erased form, but they must still implement
    /// [`Clone`], [`Eq`], [`Hash`], and [`fmt::Debug`] so the containing
    /// [`Attributes`] remains cloneable, comparable, hashable, and printable.
    ///
    pub fn insert<T>(&mut self, key: impl Into<Cow<'static, str>>, value: T)
    where
        T: Any + Clone + Eq + Hash + fmt::Debug + Send + Sync + 'static,
    {
        self.insert_value(key.into(), Arc::new(NamedAttributeValue(value)));
    }

    /// Inserts a boolean attribute using a shared static `Arc`, avoiding a heap
    /// allocation per boolean flag (such as `specta:nullable` on every `Option` field).
    pub(crate) fn insert_bool(&mut self, key: impl Into<Cow<'static, str>>, value: bool) {
        static TRUE: OnceLock<Arc<dyn DynAttributeValue>> = OnceLock::new();
        static FALSE: OnceLock<Arc<dyn DynAttributeValue>> = OnceLock::new();
        let shared = if value {
            TRUE.get_or_init(|| Arc::new(NamedAttributeValue(true)))
        } else {
            FALSE.get_or_init(|| Arc::new(NamedAttributeValue(false)))
        };
        self.insert_value(key.into(), Arc::clone(shared));
    }

    /// Extends `self` with entries from `other`.
    ///
    /// If both collections contain the same key, the value from `other`
    /// replaces the existing entry in `self`.
    ///
    pub fn extend(&mut self, other: Self) {
        if self.0.is_empty() {
            self.0 = other.0;
            return;
        }
        for (key, value) in other.0 {
            self.insert_value(key, value);
        }
    }

    /// Removes the entry under `key`, returning `true` when an entry was
    /// present.
    ///
    pub fn remove(&mut self, key: &str) -> bool {
        self.0
            .iter()
            .position(|(k, _)| k == key)
            .map(|index| self.0.swap_remove(index))
            .is_some()
    }

    /// Returns `true` if an attribute entry is present for `key`.
    pub fn contains_key(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// Returns the raw type-erased value for a named attribute.
    ///
    /// This is useful when the expected type is not known until runtime.
    /// Prefer [`Attributes::get_as`] when you know the concrete type.
    ///
    pub fn get(&self, key: &str) -> Option<&dyn Any> {
        self.find(key).map(|value| value.value_any())
    }

    /// Iterates over the stored entries as `(key, value)` pairs, in no
    /// particular order.
    ///
    /// Reading every entry once is cheaper than probing for many keys that are
    /// mostly absent, which is what a consumer that understands a whole family
    /// of attributes would otherwise do.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &dyn Any)> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_ref(), value.value_any()))
    }

    /// Returns a typed reference to the named attribute value.
    ///
    /// Returns `None` when the key is missing or when the stored value has a
    /// different type than `T`.
    ///
    pub fn get_as<T: Any + 'static>(&self, key: &str) -> Option<&T> {
        self.find(key)
            .and_then(|value| value.value_any().downcast_ref::<T>())
    }
}

impl PartialEq for Attributes {
    fn eq(&self, other: &Self) -> bool {
        // Keys are unique, so equal lengths plus every entry of `self` matching
        // one of `other` means the two hold the same entries in any order.
        self.0.len() == other.0.len()
            && self.0.iter().all(|(key, value)| {
                other
                    .find(key)
                    .is_some_and(|other| value.eq_dyn(other.as_ref()))
            })
    }
}

impl Eq for Attributes {}

impl Hash for Attributes {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // The entries are unordered, so two equal `Attributes` can iterate in
        // different orders. Adding the per-entry hashes is commutative, which
        // keeps the hash order-independent without collecting the entries into
        // a temporary vector and sorting it. Every datatype that carries
        // attributes hashes through here, and a consumer that keys a map by
        // datatype (such as the OpenAPI exporter) paid one allocation per entry.
        let mut combined = 0u64;
        for (key, value) in &self.0 {
            let mut hasher = DefaultHasher::new();
            key.hash(&mut hasher);
            value.hash_dyn(&mut hasher);
            combined = combined.wrapping_add(hasher.finish());
        }

        self.0.len().hash(state);
        combined.hash(state);
    }
}

impl fmt::Debug for Attributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut entries = self.0.iter().collect::<Vec<_>>();
        entries.sort_by(|(left, _), (right, _)| left.cmp(right));

        let mut map = f.debug_map();
        for (key, value) in entries {
            map.entry(key, &fmt::from_fn(|f| value.fmt_dyn(f)));
        }
        map.finish()
    }
}
