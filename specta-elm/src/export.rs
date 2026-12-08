//! Output targets and the [`Exporter`] trait.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

use specta::{
    Types,
    datatype::{DataType, Fields, NamedDataType, NamedReference, NamedReferenceType, Reference},
};

use crate::{
    Error, Project,
    elm::{COMMENT_SYMBOL, EXTENSION, PRELUDE},
    module::ModuleImports,
    types::primitive::render_declaration,
};

/// The files an [`Exporter`] produced, keyed by path.
pub type FileRegistry = BTreeMap<PathBuf, String>;

/// Renders a [`Types`] collection into files.
pub trait Exporter {
    /// Render the name used to reference a named type from another type.
    fn format_reference(&self, reference: &NamedReference, types: &Types) -> Result<String, Error>;

    /// Render every type into the files this exporter writes.
    fn render(&self, types: &Types) -> Result<FileRegistry, Error>;

    /// Render every type and write the files into the project.
    fn export(&self, types: &Types) -> Result<(), Error> {
        for (path, content) in self.render(types)? {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|source| Error::create_dir(parent.to_path_buf(), source))?;
            }
            std::fs::write(&path, content)
                .map_err(|source| Error::write_file(path.clone(), source))?;
        }

        Ok(())
    }
}

/// A description of where an [`Exporter`] should write its output.
///
/// Converted into an [`Exporter`] bound to a [`Project`] via [`IntoExporter`].
pub trait IntoExporter {
    /// The exporter this output renders with.
    type Output: Exporter;

    /// Bind this output to `project`.
    fn into_exporter(self, project: &Project) -> Result<Self::Output, Error>;
}

/// Render every type into a single module, such as `Types.elm`.
#[derive(Debug, Clone, Copy)]
pub struct SingleFileOutput<'a>(pub &'a str);

impl IntoExporter for SingleFileOutput<'_> {
    type Output = SingleFileExporter;

    fn into_exporter(self, project: &Project) -> Result<Self::Output, Error> {
        let source_dir = project
            .source_directories()
            .first()
            .ok_or_else(Error::missing_source_directory)?;

        let relative = PathBuf::from(self.0).with_extension("");
        let module = relative
            .components()
            .map(|segment| segment.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join(".");

        if !is_elm_module_name(&module) {
            return Err(Error::invalid_module_name(module));
        }

        Ok(SingleFileExporter {
            target: source_dir.join(&relative).with_extension(EXTENSION),
            module,
        })
    }
}

/// Render every type into `Msg.elm`.
///
/// `Msg` is the module the Elm architecture expects to hold the types which are
/// passed around by an application's `update` function.
#[derive(Debug, Clone, Copy, Default)]
pub struct MsgFileOutput;

impl IntoExporter for MsgFileOutput {
    type Output = SingleFileExporter;

    fn into_exporter(self, project: &Project) -> Result<Self::Output, Error> {
        SingleFileOutput("Msg").into_exporter(project)
    }
}

/// Renders every type into a single Elm module.
#[derive(Debug, Clone)]
pub struct SingleFileExporter {
    target: PathBuf,
    module: String,
}

impl Exporter for SingleFileExporter {
    fn format_reference(&self, reference: &NamedReference, types: &Types) -> Result<String, Error> {
        types
            .get(reference)
            .map(|ndt| ndt.name.to_string())
            .ok_or_else(|| Error::dangling_named_reference("<reference>", format!("{reference:?}")))
    }

    fn render(&self, types: &Types) -> Result<FileRegistry, Error> {
        validate_no_recursive_alias(types)?;

        let mut declarations = String::new();
        let mut imports = ModuleImports::default();

        // Two declarations with the same Elm name would produce invalid Elm.
        // Macro twins now get distinct identities, so this is reachable where it
        // used to merge silently.
        let mut names = std::collections::HashMap::new();
        for ndt in types.iter_sorted().filter(|ndt| ndt.ty.is_some()) {
            let name = ndt.name.to_string();
            let rust_path = if ndt.module_path.is_empty() {
                ndt.name.to_string()
            } else {
                format!("{}::{}", ndt.module_path, ndt.name)
            };
            let path = format!(
                "{rust_path} ({}:{}:{})",
                ndt.location.file(),
                ndt.location.line(),
                ndt.location.column()
            );
            if let Some(first) = names.insert(name.clone(), path.clone()) {
                return Err(Error::duplicate_type_name(name, first, path));
            }
            render_declaration(&mut declarations, &mut imports, self, types, &ndt.into())?;
        }

        let mut content = format!(
            "module {} exposing (..)\n{COMMENT_SYMBOL}{PRELUDE}\n\n",
            self.module
        );

        let imports = imports.render();
        if !imports.is_empty() {
            content.push_str(&imports);
            content.push_str("\n\n");
        }
        content.push_str(&declarations);

        Ok(FileRegistry::from([(
            self.target.clone(),
            normalise_source(&content),
        )]))
    }
}

/// Trim trailing whitespace and trailing blank lines so output is stable.
fn normalise_source(content: &str) -> String {
    let content = content
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");

    format!("{}\n", content.trim_end())
}

/// Whether `name` is a valid Elm module name, such as `Api.Types`.
fn is_elm_module_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('.').all(|segment| {
            let mut chars = segment.chars();
            chars.next().is_some_and(|c| c.is_ascii_uppercase())
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// Reject a struct that is part of a cycle of record aliases.
///
/// Elm type alias declarations are expanded at every use, so an alias that
/// refers back to itself - directly or through another alias - forms an
/// infinite type the compiler rejects. A recursive custom type is fine, and so
/// is a record alias that reaches a recursive custom type, so only edges between
/// struct declarations participate in the check.
fn validate_no_recursive_alias(types: &Types) -> Result<(), Error> {
    let structs = types
        .iter_references()
        .filter(|(_, ndt)| matches!(ndt.ty, Some(DataType::Struct(_))))
        .map(|(reference, ndt)| (reference.with_generics(Vec::new()), ndt))
        .collect::<HashMap<_, _>>();

    let mut edges = HashMap::<NamedReference, Vec<NamedReference>>::new();
    for (reference, ndt) in &structs {
        let Some(DataType::Struct(strct)) = &ndt.ty else {
            continue;
        };
        let mut targets = Vec::new();
        collect_alias_references(&strct.fields, &structs, &mut targets);
        edges.insert(reference.clone(), targets);
    }

    let mut state = HashMap::<NamedReference, VisitState>::new();
    edges
        .keys()
        .try_for_each(|reference| visit_alias(reference, &structs, &edges, &mut state))
}

#[derive(Clone, Copy)]
enum VisitState {
    Visiting,
    Done,
}

/// Mark every struct reachable from `start`, erroring on a back edge.
///
/// The walk keeps its own stack instead of recursing: a long chain of aliases is
/// not recursive, so it must not overflow the thread's stack before the
/// renderer - which renders one declaration at a time - would.
fn visit_alias(
    start: &NamedReference,
    structs: &HashMap<NamedReference, &NamedDataType>,
    edges: &HashMap<NamedReference, Vec<NamedReference>>,
    state: &mut HashMap<NamedReference, VisitState>,
) -> Result<(), Error> {
    if state.contains_key(start) {
        return Ok(());
    }

    state.insert(start.clone(), VisitState::Visiting);
    let mut stack = vec![(start.clone(), 0usize)];
    while let Some((node, index)) = stack.last_mut() {
        let children = edges.get(node).map_or(&[][..], Vec::as_slice);
        let Some(child) = children.get(*index) else {
            state.insert(node.clone(), VisitState::Done);
            stack.pop();
            continue;
        };
        *index += 1;

        match state.get(child) {
            Some(VisitState::Done) => {}
            Some(VisitState::Visiting) => return Err(recursive_alias_error(child, structs)),
            None => {
                state.insert(child.clone(), VisitState::Visiting);
                stack.push((child.clone(), 0));
            }
        }
    }
    Ok(())
}

fn recursive_alias_error(
    reference: &NamedReference,
    structs: &HashMap<NamedReference, &NamedDataType>,
) -> Error {
    match structs.get(reference) {
        Some(ndt) => Error::unsupported(
            rust_type_path(ndt),
            "Elm type aliases are expanded at every use, so this record cannot refer back to itself",
        ),
        None => Error::dangling_named_reference("<alias>", format!("{reference:?}")),
    }
}

/// Collect the struct declarations whose bodies a struct alias expands.
fn collect_alias_references(
    fields: &Fields,
    structs: &HashMap<NamedReference, &NamedDataType>,
    targets: &mut Vec<NamedReference>,
) {
    match fields {
        Fields::Unit => {}
        Fields::Unnamed(fields) => fields
            .fields
            .iter()
            .filter_map(|field| field.ty.as_ref())
            .for_each(|ty| collect_alias_references_from(ty, structs, targets)),
        Fields::Named(fields) => fields
            .fields
            .iter()
            .filter_map(|(_, field)| field.ty.as_ref())
            .for_each(|ty| collect_alias_references_from(ty, structs, targets)),
    }
}

fn collect_alias_references_from(
    ty: &DataType,
    structs: &HashMap<NamedReference, &NamedDataType>,
    targets: &mut Vec<NamedReference>,
) {
    match ty {
        DataType::Primitive(_)
        | DataType::Generic(_)
        | DataType::Reference(Reference::Opaque(_)) => {}
        DataType::Nullable(inner) => collect_alias_references_from(inner, structs, targets),
        DataType::List(list) => collect_alias_references_from(&list.ty, structs, targets),
        DataType::Map(map) => {
            collect_alias_references_from(map.key_ty(), structs, targets);
            collect_alias_references_from(map.value_ty(), structs, targets);
        }
        DataType::Tuple(tuple) => tuple
            .elements
            .iter()
            .for_each(|ty| collect_alias_references_from(ty, structs, targets)),
        DataType::Struct(strct) => collect_alias_references(&strct.fields, structs, targets),
        // A custom type is a real Elm type, not an expansion, so recursion
        // through an enum is allowed.
        DataType::Enum(_) => {}
        DataType::Intersection(types) => types
            .iter()
            .for_each(|ty| collect_alias_references_from(ty, structs, targets)),
        DataType::Reference(Reference::Named(reference)) => match &reference.inner {
            NamedReferenceType::Inline { dt, .. } => {
                collect_alias_references_from(dt, structs, targets);
            }
            NamedReferenceType::Reference { generics, .. } => {
                let reference = reference.with_generics(Vec::new());
                if structs.contains_key(&reference) {
                    targets.push(reference);
                }
                generics
                    .iter()
                    .for_each(|(_, ty)| collect_alias_references_from(ty, structs, targets));
            }
            // The reference resolver reports an inline cycle on its own.
            NamedReferenceType::Recursive(_) => {}
        },
    }
}

fn rust_type_path(ndt: &NamedDataType) -> String {
    if ndt.module_path.is_empty() {
        ndt.name.to_string()
    } else {
        format!("{}::{}", ndt.module_path, ndt.name)
    }
}
