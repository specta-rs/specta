use std::{borrow::Cow, error};

use crate::{Types, datatype::DataType};

/// Error type returned by [`Format`] callbacks.
pub type FormatError = Box<dyn error::Error + Send + Sync + 'static>;

/// A formatting failure annotated with what was being formatted.
#[derive(Debug)]
pub(crate) struct FormatContext {
    context: String,
    source: FormatError,
}

impl std::fmt::Display for FormatContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "while formatting {}: {}", self.context, self.source)
    }
}

impl error::Error for FormatContext {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

pub(crate) fn with_context(context: String, source: FormatError) -> FormatError {
    Box::new(FormatContext { context, source })
}

/// Applies `format` to `types` and returns the graph an exporter should render.
///
/// This is the free-function form of [`Types::format`], which documents the
/// traversal contract shared by every exporter.
pub fn format_types(
    types: &crate::Types,
    format: &dyn Format,
) -> std::result::Result<crate::Types, FormatError> {
    types.format(format)
}

/// The format is used to inform Specta how the Serialize/Deserialization layer handles types.
///
/// This allows them to rewrite the collected types and encountered datatypes to apply format-specific macro attributes or behaviour.
///
/// Currently we have support for:
///  - [serde](https://docs.rs/specta) via [`specta-serde`](https://docs.rs/specta-serde)
///
pub trait Format {
    /// Apply a map function to the full [`Types`] collection.
    ///
    /// Returns [`Cow::Borrowed`] when no changes are needed, or
    /// [`Cow::Owned`] when the formatter produces a transformed collection.
    fn map_types<'a>(
        &'a self,
        types: &'a Types,
    ) -> std::result::Result<Cow<'a, Types>, FormatError>;

    /// Map an individual [`DataType`] with access to the surrounding [`Types`].
    ///
    /// `types` must be the collection returned by [`map_types`](Format::map_types)
    /// for the same graph, not the collection that was passed into it. Formats
    /// may rely on this to skip work `map_types` already did, such as
    /// validating the declarations `dt` references, so passing any other
    /// collection can silently accept datatypes the format would reject.
    ///
    /// Returns [`Cow::Borrowed`] when no changes are needed, or
    /// [`Cow::Owned`] when the formatter produces a transformed datatype.
    ///
    /// [`Types::format`] then descends into the children of a borrowed result
    /// or of an owned result equal to `dt`. An owned result that differs from
    /// `dt` ends the walk at that node: the formatter owns that subtree, so a
    /// formatter that rewrites a struct's fields never sees the nodes inside it.
    fn map_type<'a>(
        &'a self,
        types: &'a Types,
        dt: &'a DataType,
    ) -> std::result::Result<Cow<'a, DataType>, FormatError>;
}

impl<T: Format + ?Sized> Format for &T {
    fn map_types<'a>(
        &'a self,
        types: &'a Types,
    ) -> std::result::Result<Cow<'a, Types>, FormatError> {
        (**self).map_types(types)
    }

    fn map_type<'a>(
        &'a self,
        types: &'a Types,
        dt: &'a DataType,
    ) -> std::result::Result<Cow<'a, DataType>, FormatError> {
        (**self).map_type(types, dt)
    }
}

impl<T: Format + ?Sized> Format for Box<T> {
    fn map_types<'a>(
        &'a self,
        types: &'a Types,
    ) -> std::result::Result<Cow<'a, Types>, FormatError> {
        (**self).map_types(types)
    }

    fn map_type<'a>(
        &'a self,
        types: &'a Types,
        dt: &'a DataType,
    ) -> std::result::Result<Cow<'a, DataType>, FormatError> {
        (**self).map_type(types, dt)
    }
}

// Assert dyn-safety
const _: Option<&dyn Format> = None;
