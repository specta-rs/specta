//! Where the generated Swift must break a recursive value type.
//!
//! Swift lays a struct or enum out inline, so a value type that contains itself
//! needs something on the cycle stored out of line: an `indirect` enum case, or
//! a struct property behind the generated `SpectaIndirect` wrapper. This is
//! computed once per export from the strongly connected components of the graph
//! of named types each type stores inline.

use std::collections::{HashMap, HashSet};

use specta::{
    Types,
    datatype::{DataType, Fields, NamedDataType, NamedReferenceType, Reference},
};

use crate::primitives::renders_as_array;

type Key = *const NamedDataType;

/// The enum cases to mark `indirect` and the struct properties to box.
#[derive(Debug, Default)]
pub(crate) struct Recursion {
    /// An enum and the name of one of its variants.
    indirect_cases: HashSet<(Key, String)>,
    /// A struct and the declared position of one of its fields.
    boxed_fields: HashSet<(Key, usize)>,
}

impl Recursion {
    pub(crate) fn new(types: &Types) -> Self {
        Graph::new(types).analyse()
    }

    /// Whether the variant's case must be `indirect`.
    pub(crate) fn is_indirect_case(&self, ndt: &NamedDataType, variant: &str) -> bool {
        self.indirect_cases
            .contains(&(std::ptr::from_ref(ndt), variant.to_string()))
    }

    /// Whether the field at the declared `index` must be stored out of line.
    pub(crate) fn is_boxed_field(&self, ndt: &NamedDataType, index: usize) -> bool {
        self.boxed_fields
            .contains(&(std::ptr::from_ref(ndt), index))
    }

    /// Whether any property is boxed, so the `SpectaIndirect` helper is needed.
    pub(crate) fn needs_helper(&self) -> bool {
        !self.boxed_fields.is_empty()
    }
}

/// A struct field or an enum variant, with the named types it stores inline.
struct Slot<'a> {
    /// The declared field position, or the variant name.
    key: SlotKey<'a>,
    /// The slot's types, which hold the generic parameters it stores.
    tys: Vec<&'a DataType>,
    /// Whether the field is an `Option`, the preferred property to box.
    optional: bool,
    /// The nodes this slot stores inline, once generic arguments are followed.
    targets: Vec<usize>,
}

enum SlotKey<'a> {
    Field(usize),
    Variant(&'a str),
}

struct Node<'a> {
    ndt: &'a NamedDataType,
    is_enum: bool,
    slots: Vec<Slot<'a>>,
    /// Which of the type's generic parameters it stores inline.
    stored: Vec<bool>,
}

struct Graph<'a> {
    types: &'a Types,
    nodes: Vec<Node<'a>>,
    index: HashMap<Key, usize>,
}

impl<'a> Graph<'a> {
    fn new(types: &'a Types) -> Self {
        let nodes = types
            .into_sorted_iter()
            .filter_map(|ndt| {
                let (is_enum, slots) = match ndt.ty.as_ref()? {
                    DataType::Struct(strct) => (false, field_slots(&strct.fields)),
                    DataType::Tuple(tuple) => (
                        false,
                        tuple
                            .elements
                            .iter()
                            .enumerate()
                            .map(|(index, ty)| Slot::field(index, ty))
                            .collect(),
                    ),
                    DataType::Enum(enm) => (
                        true,
                        enm.variants
                            .iter()
                            .filter(|(_, variant)| !variant.skip)
                            .map(|(name, variant)| Slot {
                                key: SlotKey::Variant(name),
                                tys: fields_tys(&variant.fields).collect(),
                                optional: false,
                                targets: Vec::new(),
                            })
                            .collect(),
                    ),
                    _ => return None,
                };
                Some(Node {
                    ndt,
                    is_enum,
                    slots,
                    stored: vec![false; ndt.generics.len()],
                })
            })
            .collect::<Vec<_>>();
        let index = nodes
            .iter()
            .enumerate()
            .map(|(i, node)| (std::ptr::from_ref(node.ndt), i))
            .collect();
        let mut graph = Self {
            types,
            nodes,
            index,
        };
        graph.resolve_stored_generics();
        graph.resolve_targets();
        graph
    }

    /// Find which generic parameters each type stores inline. Storing one
    /// can depend on another type's parameters, so iterate to a fixpoint.
    fn resolve_stored_generics(&mut self) {
        loop {
            let mut changed = false;
            for i in 0..self.nodes.len() {
                let node = &self.nodes[i];
                let mut stored = node.stored.clone();
                for ty in node.slots.iter().flat_map(|slot| &slot.tys) {
                    self.walk(
                        ty,
                        &mut |param| {
                            if let Some(position) =
                                node.ndt.generics.iter().position(|g| g.name == param)
                            {
                                stored[position] = true;
                            }
                        },
                        &mut |_| {},
                    );
                }
                if stored != self.nodes[i].stored {
                    self.nodes[i].stored = stored;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn resolve_targets(&mut self) {
        for i in 0..self.nodes.len() {
            for s in 0..self.nodes[i].slots.len() {
                let mut targets = Vec::new();
                for ty in &self.nodes[i].slots[s].tys {
                    self.walk(ty, &mut |_| {}, &mut |node| {
                        if !targets.contains(&node) {
                            targets.push(node);
                        }
                    });
                }
                self.nodes[i].slots[s].targets = targets;
            }
        }
    }

    /// Visit what `ty` stores inline: each generic parameter by name and each
    /// named type by node. A generic type's arguments are followed only where
    /// it stores the matching parameter, so `Wrapper<Box<Self>>` reaches `Self`
    /// but `GenWrap<Self>` over `Vec<T>` does not.
    fn walk(&self, ty: &DataType, param: &mut impl FnMut(&str), node: &mut impl FnMut(usize)) {
        match ty {
            DataType::Primitive(_)
            | DataType::List(_)
            | DataType::Map(_)
            | DataType::Reference(Reference::Opaque(_)) => {}
            DataType::Generic(generic) => param(generic.name()),
            DataType::Nullable(inner) => self.walk(inner, param, node),
            DataType::Tuple(tuple) => {
                for element in &tuple.elements {
                    self.walk(element, param, node);
                }
            }
            DataType::Intersection(elements) => {
                for element in elements {
                    self.walk(element, param, node);
                }
            }
            DataType::Struct(strct) => {
                for ty in fields_tys(&strct.fields) {
                    self.walk(ty, param, node);
                }
            }
            DataType::Enum(enm) => {
                for ty in enm.variants.iter().flat_map(|(_, v)| fields_tys(&v.fields)) {
                    self.walk(ty, param, node);
                }
            }
            DataType::Reference(Reference::Named(reference)) => {
                let Some(ndt) = self.types.get(reference) else {
                    return;
                };
                let target = self.index.get(&std::ptr::from_ref(ndt)).copied();
                match &reference.inner {
                    // An inline struct or enum renders as its declaration;
                    // anything else is spliced in.
                    NamedReferenceType::Inline { dt, .. } => match (dt.as_ref(), target) {
                        (DataType::Struct(_) | DataType::Enum(_), Some(target)) => node(target),
                        _ => self.walk(dt, param, node),
                    },
                    NamedReferenceType::Recursive(_) => {
                        if let Some(target) = target {
                            node(target);
                        }
                    }
                    NamedReferenceType::Reference { generics, .. } => {
                        if renders_as_array(ndt) {
                            return;
                        }
                        if let Some(target) = target {
                            node(target);
                        }
                        for (generic, argument) in generics {
                            // A type without a body to inspect is assumed to
                            // store its arguments.
                            let stored = target.is_none_or(|target| {
                                let target = &self.nodes[target];
                                target
                                    .ndt
                                    .generics
                                    .iter()
                                    .position(|g| g.name == *generic.name())
                                    .is_none_or(|position| target.stored[position])
                            });
                            if stored {
                                self.walk(argument, param, node);
                            }
                        }
                    }
                }
            }
        }
    }

    fn analyse(&self) -> Recursion {
        let mut recursion = Recursion::default();

        // A case is `indirect` when it stores a type that leads back to its
        // enum, which is exactly a type in the enum's component.
        let components = strongly_connected(self.nodes.len(), |n| self.edges(n, &recursion));
        for (i, node) in self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.is_enum)
        {
            for slot in &node.slots {
                if let SlotKey::Variant(name) = slot.key
                    && slot.targets.iter().any(|&t| components[t] == components[i])
                {
                    recursion
                        .indirect_cases
                        .insert((std::ptr::from_ref(node.ndt), name.to_string()));
                }
            }
        }

        // Every cycle through an enum now has an `indirect` case, so what is
        // left runs through structs alone. Box one property per cycle,
        // preferring an `Option`, until none remain.
        loop {
            let components = strongly_connected(self.nodes.len(), |n| self.edges(n, &recursion));
            let mut boxed = HashMap::new();
            for (i, node) in self.nodes.iter().enumerate() {
                for slot in &node.slots {
                    let SlotKey::Field(index) = slot.key else {
                        continue;
                    };
                    let key = (std::ptr::from_ref(node.ndt), index);
                    if node.is_enum
                        || recursion.boxed_fields.contains(&key)
                        || !slot.targets.iter().any(|&t| components[t] == components[i])
                    {
                        continue;
                    }
                    let candidate = (
                        (!slot.optional, &node.ndt.name, &node.ndt.module_path, index),
                        key,
                    );
                    boxed
                        .entry(components[i])
                        .and_modify(|best: &mut (_, _)| {
                            if candidate.0 < best.0 {
                                *best = candidate;
                            }
                        })
                        .or_insert(candidate);
                }
            }
            if boxed.is_empty() {
                return recursion;
            }
            recursion
                .boxed_fields
                .extend(boxed.into_values().map(|(_, key)| key));
        }
    }

    /// The nodes `n` stores inline, without its `indirect` cases and boxed
    /// properties.
    fn edges<'s>(&'s self, n: usize, recursion: &'s Recursion) -> impl Iterator<Item = usize> + 's {
        let node = &self.nodes[n];
        let key = std::ptr::from_ref(node.ndt);
        node.slots
            .iter()
            .filter(move |slot| match slot.key {
                SlotKey::Field(index) => !recursion.boxed_fields.contains(&(key, index)),
                SlotKey::Variant(name) => {
                    !recursion.indirect_cases.contains(&(key, name.to_string()))
                }
            })
            .flat_map(|slot| slot.targets.iter().copied())
    }
}

impl<'a> Slot<'a> {
    fn field(index: usize, ty: &'a DataType) -> Self {
        Self {
            key: SlotKey::Field(index),
            tys: vec![ty],
            optional: matches!(ty, DataType::Nullable(_)),
            targets: Vec::new(),
        }
    }
}

fn field_slots(fields: &Fields) -> Vec<Slot<'_>> {
    crate::primitives::fields_iter(fields)
        .enumerate()
        .filter_map(|(index, field)| Some(Slot::field(index, field.ty.as_ref()?)))
        .collect()
}

fn fields_tys(fields: &Fields) -> impl Iterator<Item = &DataType> {
    crate::primitives::fields_iter(fields).filter_map(|field| field.ty.as_ref())
}

/// Label each node with its strongly connected component (Tarjan's algorithm,
/// iterative so a long chain of types cannot overflow the stack). A node is in
/// a cycle when an edge leads back into its own component.
fn strongly_connected<I: Iterator<Item = usize>>(
    len: usize,
    edges: impl Fn(usize) -> I,
) -> Vec<usize> {
    const UNVISITED: usize = usize::MAX;
    let mut index = vec![UNVISITED; len];
    let mut low = vec![0; len];
    let mut on_stack = vec![false; len];
    let mut component = vec![UNVISITED; len];
    let mut stack = Vec::new();
    let mut next = 0;
    let mut components = 0;

    for root in 0..len {
        if index[root] != UNVISITED {
            continue;
        }
        let mut frames = vec![(root, edges(root))];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;

        while let Some((n, successors)) = frames.last_mut() {
            let n = *n;
            if let Some(m) = successors.next() {
                if index[m] == UNVISITED {
                    index[m] = next;
                    low[m] = next;
                    next += 1;
                    stack.push(m);
                    on_stack[m] = true;
                    frames.push((m, edges(m)));
                } else if on_stack[m] {
                    low[n] = low[n].min(index[m]);
                }
                continue;
            }
            frames.pop();
            if let Some((parent, _)) = frames.last() {
                low[*parent] = low[*parent].min(low[n]);
            }
            if low[n] == index[n] {
                while let Some(m) = stack.pop() {
                    on_stack[m] = false;
                    component[m] = components;
                    if m == n {
                        break;
                    }
                }
                components += 1;
            }
        }
    }
    component
}
