use super::TagLayers;
use std::{borrow::Cow, collections::HashMap};

impl TagLayers {
    /// Resolve all tags after the pack stack has been folded. Dependencies
    /// between strongly connected components are built once. Within a cycle,
    /// each tag gets its own depth-first traversal in entry order, skipping
    /// references to active ancestors. If the component contains removals,
    /// build each root's direct references in independent traversals with
    /// the root excluded. A later reference can then restore an item that
    /// a previous branch added and the root removed.
    /// Each traversal visits the component at most once. Acyclic tags are
    /// built once and can be shared by all traversals.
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
            let has_removals = tags
                .iter()
                .any(|&tag| layers[tag].0.iter().any(|(_, remove)| *remove));
            for root in tags {
                let build = |tag: usize, partial: &HashMap<usize, Vec<String>>| {
                    layers[tag].build_ordered(|name| {
                        let members = match index.get(name) {
                            Some(&id) if component_of[id] == component => {
                                partial.get(&id).map_or(&[][..], Vec::as_slice)
                            }
                            Some(&id) => resolved[id].as_slice(),
                            None => &[],
                        };
                        members.iter().map(|id| Cow::Borrowed(id.as_str()))
                    })
                };
                let mut build_branch = |start, excluded| {
                    let order = postorder([start], &dependencies, |tag| {
                        component_of[tag] == component
                            && Some(tag) != excluded
                            && !std::mem::replace(&mut seen[tag], true)
                    });
                    let mut partial = HashMap::with_capacity(order.len());
                    for tag in order {
                        seen[tag] = false;
                        let members = build(tag, &partial);
                        partial.insert(tag, members);
                    }
                    partial
                        .remove(&start)
                        .expect("traversal builds its start tag")
                };

                let members = if has_removals {
                    // Context-dependent subtags are shared only within one branch.
                    // Cache duplicate references from this root by their branch start.
                    let mut branches = HashMap::new();
                    for &child in &dependencies[root] {
                        if child != root && component_of[child] == component {
                            branches
                                .entry(child)
                                .or_insert_with(|| build_branch(child, Some(root)));
                        }
                    }
                    build(root, &branches)
                } else {
                    build_branch(root, None)
                };
                resolved[root] = members;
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
            #[cfg(test)]
            super::work_budget::check_step();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tag_layers::work_budget;
    use serde_json::json;

    #[test]
    fn dense_cycle_with_removals_and_a_shared_diamond_has_bounded_work() {
        let mut tags = HashMap::new();
        for tag in 0..9 {
            let values: Vec<_> = (0..9)
                .filter(|&other| other != tag)
                .map(|other| format!("#test:cycle/{other}"))
                .chain(["#test:join/0".into()])
                .collect();
            tags.insert(
                format!("test:cycle/{tag}"),
                TagLayers::from_file(&json!({"values": values, "remove": ["dirt"]})),
            );
        }
        for depth in 0..40 {
            for side in ["left", "right"] {
                tags.insert(
                    format!("test:{side}/{depth}"),
                    TagLayers::from_file(&json!({"values": [format!("#test:join/{}", depth + 1)]})),
                );
            }
            tags.insert(
                format!("test:join/{depth}"),
                TagLayers::from_file(&json!({"values": [format!("#test:left/{depth}"), format!("#test:right/{depth}")]})),
            );
        }
        tags.insert(
            "test:join/40".into(),
            TagLayers::from_file(&json!({"values": ["stick", "dirt"]})),
        );

        let resolved = work_budget::with_limit(10_000, || TagLayers::resolve_all(tags));
        for tag in 0..9 {
            assert_eq!(resolved[&format!("test:cycle/{tag}")], ["minecraft:stick"]);
        }
    }
}
