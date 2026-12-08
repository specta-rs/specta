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
    /// `types` must belong to the same formatting run as `dt`: either the
    /// collection returned by [`map_types`](Format::map_types), or a graph
    /// [`Types::format`] produced from that result. Exporters that format a
    /// single datatype without walking a whole graph pass the latter. Formats
    /// may rely on this to skip work `map_types` already did, such as
    /// validating the declarations `dt` references, so passing a collection
    /// from anywhere else can silently accept datatypes the format would
    /// reject.
    ///
    /// Returns [`Cow::Borrowed`] when no changes are needed, or
    /// [`Cow::Owned`] when the formatter produces a transformed datatype.
    ///
    /// [`Types::format`] then descends into the children of a result equal to
    /// `dt`, borrowed or owned. A result that differs from `dt`, borrowed or
    /// owned, ends the walk at that node: the formatter owns that subtree, so a
    /// formatter that rewrites a struct's fields never sees the nodes inside
    /// it, and the children of a replacement it returns are not formatted.
    fn map_type<'a>(
        &'a self,
        types: &'a Types,
        dt: &'a DataType,
    ) -> std::result::Result<Cow<'a, DataType>, FormatError>;

    /// Whether [`map_types`](Format::map_types) returns every declaration body
    /// and generic default already in its final shape.
    ///
    /// By default [`Types::format`] offers every node of every declaration to
    /// [`map_type`](Format::map_type) after `map_types` has run, so a format
    /// that only implements `map_type` still reaches nested datatypes. A format
    /// whose `map_types` already rewrites the whole graph would only repeat that
    /// work, so it can return `true` to skip the walk. Roots are still formatted
    /// with `map_type`, and exporters still call it for datatypes that are not
    /// part of the graph.
    fn map_types_formats_declarations(&self) -> bool {
        false
    }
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

    fn map_types_formats_declarations(&self) -> bool {
        (**self).map_types_formats_declarations()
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

    fn map_types_formats_declarations(&self) -> bool {
        (**self).map_types_formats_declarations()
    }
}

// Assert dyn-safety
const _: Option<&dyn Format> = None;
