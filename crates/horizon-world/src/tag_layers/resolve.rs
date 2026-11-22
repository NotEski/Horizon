use super::TagLayers;
use std::{borrow::Cow, collections::HashMap};

impl TagLayers {
    /// Resolve all tags after the pack stack has been folded. Dependencies
    /// between strongly connected components are built once. Within a cycle,
    /// each tag gets its own depth-first traversal in entry order, skipping
    /// references to active ancestors. Only the root's result can leave that
    /// traversal, since the other results may have skipped different edges.
    /// The graph walk is linear for acyclic tags and linear in the component
    /// per cyclic root. Building each list also visits its expanded members.
    pub fn resolve_all(raw: HashMap<String, Self>) -> HashMap<String, Vec<String>> {
        let (names, layers): (Vec<_>, Vec<_>) = raw.into_iter().unzip();
        let index: HashMap<_, _> = names
            .iter()
            .enumerate()
            .map(|(i, name)| (name.as_str(), i))
            .collect();
        let dependencies: Vec<Vec<_>> = layers
            .iter()
            .map(|layer| {
                layer
                    .tags()
                    .filter_map(|name| index.get(name).copied())
                    .collect()
            })
            .collect();
        let (components, component_of) = components(&dependencies);
        let mut resolved = vec![Vec::<String>::new(); names.len()];
        let mut seen = vec![false; names.len()];

        // Components come out of Kosaraju's second pass in dependents-first order.
        for (component, tags) in components.into_iter().enumerate().rev() {
            if let [tag] = tags.as_slice() {
                resolved[*tag] = layers[*tag].build_ordered(|name| {
                    let members = index
                        .get(name)
                        .map_or(&[][..], |&id| resolved[id].as_slice());
                    members.iter().map(|id| Cow::Borrowed(id.as_str()))
                });
                continue;
            }
            for &root in &tags {
                let order = postorder([root], &dependencies, |tag| {
                    component_of[tag] == component && !std::mem::replace(&mut seen[tag], true)
                });
                let mut partial = HashMap::<usize, Vec<String>>::with_capacity(order.len());
                for tag in order {
                    seen[tag] = false;
                    let members = layers[tag].build_ordered(|name| {
                        let members = match index.get(name) {
                            Some(&id) if component_of[id] == component => {
                                partial.get(&id).map_or(&[][..], Vec::as_slice)
                            }
                            Some(&id) => resolved[id].as_slice(),
                            None => &[],
                        };
                        members.iter().map(|id| Cow::Borrowed(id.as_str()))
                    });
                    partial.insert(tag, members);
                }
                resolved[root] = partial.remove(&root).expect("traversal builds its root");
            }
        }

        names.into_iter().zip(resolved).collect()
    }
}

fn components(dependencies: &[Vec<usize>]) -> (Vec<Vec<usize>>, Vec<usize>) {
    let mut dependents = vec![Vec::new(); dependencies.len()];
    for (tag, children) in dependencies.iter().enumerate() {
        for &child in children {
            dependents[child].push(tag);
        }
    }

    let mut seen = vec![false; dependencies.len()];
    let order = postorder(0..dependencies.len(), dependencies, |tag| {
        !std::mem::replace(&mut seen[tag], true)
    });
    let mut component_of = vec![usize::MAX; dependencies.len()];
    let mut components = Vec::new();
    for root in order.into_iter().rev() {
        if component_of[root] != usize::MAX {
            continue;
        }
        let component = postorder([root], &dependents, |tag| {
            if component_of[tag] == usize::MAX {
                component_of[tag] = components.len();
                true
            } else {
                false
            }
        });
        components.push(component);
    }
    (components, component_of)
}

fn postorder(
    roots: impl IntoIterator<Item = usize>,
    edges: &[Vec<usize>],
    mut enter: impl FnMut(usize) -> bool,
) -> Vec<usize> {
    enum Step {
        Enter(usize),
        Exit(usize),
    }

    let mut order = Vec::new();
    let mut pending = Vec::new();
    for root in roots {
        pending.push(Step::Enter(root));
        while let Some(step) = pending.pop() {
            match step {
                Step::Enter(tag) if enter(tag) => {
                    pending.push(Step::Exit(tag));
                    pending.extend(edges[tag].iter().rev().copied().map(Step::Enter));
                }
                Step::Exit(tag) => order.push(tag),
                Step::Enter(_) => {}
            }
        }
    }
    order
}
