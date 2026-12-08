use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use specta::datatype::Attributes;

fn hash(attributes: &Attributes) -> u64 {
    let mut hasher = DefaultHasher::new();
    attributes.hash(&mut hasher);
    hasher.finish()
}

#[test]
fn insert_replaces_an_existing_key() {
    let mut attributes = Attributes::default();
    attributes.insert("a", 1u32);
    attributes.insert("a", 2u32);

    assert_eq!(attributes.len(), 1);
    assert_eq!(attributes.get_as::<u32>("a"), Some(&2));
}

#[test]
fn get_as_requires_the_stored_type() {
    let mut attributes = Attributes::default();
    attributes.insert("a", "value".to_string());

    assert_eq!(
        attributes.get_as::<String>("a").map(String::as_str),
        Some("value")
    );
    assert_eq!(attributes.get_as::<u32>("a"), None);
    assert!(attributes.contains_key("a"));
    assert!(!attributes.contains_key("b"));
}

#[test]
fn remove_reports_whether_the_key_was_present() {
    let mut attributes = Attributes::default();
    attributes.insert("a", true);
    attributes.insert("b", true);

    assert!(attributes.remove("a"));
    assert!(!attributes.remove("a"));
    assert_eq!(attributes.len(), 1);
    assert!(attributes.contains_key("b"));
}

#[test]
fn extend_prefers_the_incoming_value() {
    let mut attributes = Attributes::default();
    attributes.insert("a", 1u32);
    attributes.insert("b", 1u32);

    let mut other = Attributes::default();
    other.insert("b", 2u32);
    other.insert("c", 2u32);
    attributes.extend(other);

    assert_eq!(attributes.len(), 3);
    assert_eq!(attributes.get_as::<u32>("a"), Some(&1));
    assert_eq!(attributes.get_as::<u32>("b"), Some(&2));
    assert_eq!(attributes.get_as::<u32>("c"), Some(&2));
}

#[test]
fn equality_and_hash_ignore_insertion_order() {
    let mut forwards = Attributes::default();
    forwards.insert("a", 1u32);
    forwards.insert("b", "two".to_string());

    let mut backwards = Attributes::default();
    backwards.insert("b", "two".to_string());
    backwards.insert("a", 1u32);

    assert_eq!(forwards, backwards);
    assert_eq!(hash(&forwards), hash(&backwards));
    assert_eq!(format!("{forwards:?}"), format!("{backwards:?}"));

    backwards.insert("a", 2u32);
    assert_ne!(forwards, backwards);
}

#[test]
fn iter_yields_every_entry() {
    let mut attributes = Attributes::default();
    attributes.insert("a", 1u32);
    attributes.insert("b", 2u32);

    let mut entries = attributes
        .iter()
        .map(|(key, value)| (key, value.downcast_ref::<u32>().copied()))
        .collect::<Vec<_>>();
    entries.sort();

    assert_eq!(entries, [("a", Some(1)), ("b", Some(2))]);
}
