use super::TagLayers;
use std::{borrow::Cow, collections::HashMap, rc::Rc};

impl TagLayers {
    /// Resolve all tags after the pack stack has been folded. Dependencies
    /// between strongly connected components are built once. Within a cycle,
    /// each tag gets its own depth-first traversal in entry order, skipping
    /// references to active ancestors. For cycles with removals, a subtag's
    /// cached members are specific to the active ancestor set at every depth.
    /// Many distinct ancestor sets are possible, so after bounded work per
    /// root, use a fixed dependency order that prunes cyclic edges. Acyclic
    /// tags are built once and shared by all traversals.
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
            // Allow several passes' worth of work per root, regardless of
            // how many different paths lead to a subtag in this component.
            let context_budget = tags
                .iter()
                .map(|&tag| layers[tag].0.len() + 1)
                .sum::<usize>()
                .saturating_mul(4);
            for root in tags {
                let cycle = CyclicTags {
                    id: component,
                    layers: &layers,
                    dependencies: &dependencies,
                    component_of: &component_of,
                    index: &index,
                    resolved: &resolved,
                };
                resolved[root] = has_removals
                    .then(|| cycle.build_with_ancestors(root, context_budget))
                    .flatten()
                    .unwrap_or_else(|| cycle.build_pruned(root, &mut seen));
            }
        }

        names.into_iter().zip(resolved).collect()
    }
}

struct CyclicTags<'a> {
    id: usize,
    layers: &'a [TagLayers],
    dependencies: &'a [Vec<usize>],
    component_of: &'a [usize],
    index: &'a HashMap<&'a str, usize>,
    resolved: &'a [Vec<String>],
}

impl CyclicTags<'_> {
    fn build<'a>(&'a self, tag: usize, local: impl Fn(usize) -> &'a [String]) -> Vec<String> {
        self.layers[tag].build_ordered(|name| {
            let members = match self.index.get(name) {
                Some(&id) if self.component_of[id] == self.id => local(id),
                Some(&id) => &self.resolved[id],
                None => &[],
            };
            members.iter().map(|id| Cow::Borrowed(id.as_str()))
        })
    }

    fn build_with_ancestors(&self, root: usize, mut work_left: usize) -> Option<Vec<String>> {
        type Context = (usize, Rc<[usize]>);
        enum Step {
            Enter(Context),
            Build(Context, Rc<[usize]>),
        }

        let root = (root, Rc::from([]));
        let mut pending = vec![Step::Enter(root.clone())];
        let mut built = HashMap::<Context, Vec<String>>::new();
        while let Some(step) = pending.pop() {
            work_left = work_left.checked_sub(1)?;
            #[cfg(test)]
            super::work_budget::check_step();
            match step {
                Step::Enter(context) => {
                    let (tag, ancestors) = &context;
                    let Err(position) = ancestors.binary_search(tag) else {
                        continue;
                    };
                    if built.contains_key(&context) {
                        continue;
                    }
                    let tag = *tag;
                    work_left = work_left.checked_sub(self.dependencies[tag].len())?;
                    // Ancestor order has no effect on which references are skipped.
                    let mut for_children = ancestors.to_vec();
                    for_children.insert(position, tag);
                    let for_children: Rc<[usize]> = for_children.into();
                    pending.push(Step::Build(context, for_children.clone()));
                    pending.extend(
                        self.dependencies[tag]
                            .iter()
                            .rev()
                            .filter(|&&child| self.component_of[child] == self.id)
                            .map(|&child| Step::Enter((child, for_children.clone()))),
                    );
                }
                Step::Build(context, for_children) => {
                    work_left = work_left.checked_sub(self.layers[context.0].0.len())?;
                    let members = self.build(context.0, |child| {
                        built
                            .get(&(child, for_children.clone()))
                            .map_or(&[][..], Vec::as_slice)
                    });
                    built.insert(context, members);
                }
            }
        }
        built.remove(&root)
    }

    fn build_pruned(&self, root: usize, seen: &mut [bool]) -> Vec<String> {
        let order = postorder([root], self.dependencies, |tag| {
            self.component_of[tag] == self.id && !std::mem::replace(&mut seen[tag], true)
        });
        // The order fixes which edges survive before any removals are applied.
        // Only edges to earlier tags are used within this component.
        let mut built = HashMap::<usize, Vec<String>>::with_capacity(order.len());
        for tag in order {
            seen[tag] = false;
            let members = self.build(tag, |child| {
                built.get(&child).map_or(&[][..], Vec::as_slice)
            });
            built.insert(tag, members);
        }
        built.remove(&root).expect("traversal builds its root")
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
