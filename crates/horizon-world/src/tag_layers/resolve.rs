use super::TagLayers;
use std::{borrow::Cow, collections::HashMap};

impl TagLayers {
    /// Resolve layered tags with iterative dependency-first memoization,
    /// as in loot tag resolution. Acyclic graphs take O(V + E) traversal
    /// work and expand each tag once in entry order, plus the cost of
    /// applying its members.
    ///
    /// For each root in a cycle, do one DFS in entry order and skip edges
    /// to active ancestors. Build each tag once in the resulting postorder.
    /// Only the root's list is published, since a different root can skip
    /// different edges. Traversal is O(V + E) per cyclic root.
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
                // An intra-component dependency missing at fold time is
                // a back-edge. Completed subtags use this root's fixed order.
                let mut local_built = HashMap::<usize, Vec<String>>::with_capacity(order.len());
                for tag in order {
                    seen[tag] = false;
                    let members = layers[tag].build_ordered(|name| {
                        let members = match index.get(name) {
                            Some(&id) if component_of[id] == component => {
                                local_built.get(&id).map_or(&[][..], Vec::as_slice)
                            }
                            Some(&id) => resolved[id].as_slice(),
                            None => &[],
                        };
                        members.iter().map(|id| Cow::Borrowed(id.as_str()))
                    });
                    local_built.insert(tag, members);
                }
                resolved[root] = local_built
                    .remove(&root)
                    .expect("traversal builds its root");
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
    fn dense_cycles_with_a_shared_diamond_have_bounded_work() {
        let mut tags = HashMap::new();
        for tag in 0..9 {
            let values: Vec<_> = (0..9)
                .filter(|&other| other != tag)
                .map(|other| format!("#test:cycle/{other}"))
                .chain(["#test:join/0".into()])
                .collect();
            tags.insert(
                format!("test:cycle/{tag}"),
                TagLayers::from_file(&json!({"values": values})),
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

        let resolved = work_budget::with_limit(3_000, || TagLayers::resolve_all(tags));
        for tag in 0..9 {
            assert_eq!(
                resolved[&format!("test:cycle/{tag}")],
                ["minecraft:stick", "minecraft:dirt"]
            );
        }
    }
}
