pub(crate) use container::*;
pub(crate) use field::*;
pub(crate) use parse::*;
pub(crate) use rustc::*;
pub(crate) use variant::*;

mod container;
mod field;
pub(crate) mod parse;
mod rustc;
mod variant;

#[derive(Clone, Copy)]
pub(crate) enum Scope {
    Container,
    Field,
    Variant,
}

impl Scope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Scope::Container => "container",
            Scope::Field => "field",
            Scope::Variant => "variant",
        }
    }
}

pub(crate) fn unsupported_specta_attr(scope: Scope, key: &syn::Ident) -> syn::Error {
    let key_str = key.to_string();
    if let Some(message) = migration_hint(scope, &key_str) {
        return syn::Error::new(key.span(), message);
    }

    syn::Error::new(
        key.span(),
        format!(
            "specta: Found unsupported {} attribute '{}'",
            scope.as_str(),
            key_str
        ),
    )
}

pub(crate) fn migration_hint(scope: Scope, key: &str) -> Option<String> {
    let replacement = match (scope, key) {
        (Scope::Container, "rename") | (Scope::Field, "rename") | (Scope::Variant, "rename") => {
            Some("#[serde(rename = \"...\")]")
        }
        (Scope::Container, "rename_all") | (Scope::Variant, "rename_all") => {
            Some("#[serde(rename_all = \"...\")]")
        }
        (Scope::Container, "tag") => Some("#[serde(tag = \"...\")]"),
        (Scope::Container, "content") => Some("#[serde(content = \"...\")]"),
        (Scope::Container, "untagged") => Some("#[serde(untagged)]"),
        (Scope::Field, "flatten") => Some("#[serde(flatten)]"),
        (Scope::Field, "skip_serializing") | (Scope::Variant, "skip_serializing") => {
            Some("#[serde(skip_serializing)]")
        }
        (Scope::Field, "skip_deserializing") | (Scope::Variant, "skip_deserializing") => {
            Some("#[serde(skip_deserializing)]")
        }
        (Scope::Field, "skip_serializing_if") => Some("#[serde(skip_serializing_if = \"...\")]"),
        _ => None,
    }?;

    Some(format!(
        "specta: `#[specta({key} ...)]` is no longer supported on {scope}s. Use `{replacement}` instead.",
        scope = scope.as_str()
    ))
}
