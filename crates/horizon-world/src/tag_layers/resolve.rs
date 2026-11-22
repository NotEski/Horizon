use super::TagLayers;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, hash_map::Entry},
};

impl TagLayers {
    /// Resolve all tags after the pack stack has been folded. Dependencies
    /// between strongly connected components are built once. Within a
    /// cycle, each root gets a depth-first traversal in entry order. Tags
    /// with removals are folded in that traversal's postorder. They skip
    /// references to their ancestors and to removal tags still to be built.
    /// Each reference from a removal tag gets a fresh additive traversal,
    /// so a later reference can restore a member even if an earlier branch
    /// reached the same tag through a cycle.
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
        let removes: Vec<_> = layers
            .iter()
            .map(|layer| layer.0.iter().any(|(_, remove)| *remove))
            .collect();
        let mut resolved = vec![Vec::<String>::new(); names.len()];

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
            let has_removals = tags.iter().any(|&tag| removes[tag]);
            for root in tags {
                let cycle = CyclicTags {
                    id: component,
                    layers: &layers,
                    dependencies: &dependencies,
                    component_of: &component_of,
                    index: &index,
                    resolved: &resolved,
                    removes: &removes,
                };
                resolved[root] = if has_removals {
                    cycle.build_with_removals(root)
                } else {
                    cycle.additions(root, &HashMap::new(), &HashSet::new())
                };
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
    removes: &'a [bool],
}

impl CyclicTags<'_> {
    fn build_with_removals(&self, root: usize) -> Vec<String> {
        let mut parents = HashMap::new();
        let order = postorder([root], self.dependencies, |tag, parent| {
            if self.component_of[tag] == self.id
                && let Entry::Vacant(entry) = parents.entry(tag)
            {
                entry.insert(parent);
                return true;
            }
            false
        });
        let mut built = HashMap::new();
        for tag in order.into_iter().filter(|&tag| self.removes[tag]) {
            let mut ancestors = HashSet::new();
            let mut parent = parents[&tag];
            while let Some(ancestor) = parent {
                ancestors.insert(ancestor);
                parent = parents[&ancestor];
            }

            // A removal can expose a repeated member. Cache only whole
            // branches against this tag's fixed ancestors and built removals.
            let mut branches = HashMap::new();
            for &child in &self.dependencies[tag] {
                branches
                    .entry(child)
                    .or_insert_with(|| self.additions(child, &built, &ancestors));
            }
            let members = self.layers[tag].build_ordered(|name| {
                self.index
                    .get(name)
                    .and_then(|child| branches.get(child))
                    .into_iter()
                    .flatten()
                    .map(|id| Cow::Borrowed(id.as_str()))
            });
            built.insert(tag, members);
        }
        if self.removes[root] {
            built.remove(&root).expect("traversal builds its root")
        } else {
            self.additions(root, &built, &HashSet::new())
        }
    }

    /// A branch has only additions. A completed tag with removals supplies
    /// its ordered list as a leaf. An unfinished one cuts the cyclic edge.
    /// A tag can contribute only on its first visit to the branch.
    fn additions(
        &self,
        start: usize,
        built: &HashMap<usize, Vec<String>>,
        ancestors: &HashSet<usize>,
    ) -> Vec<String> {
        enum Step<'a> {
            Tag(usize),
            Member(&'a str),
        }

        let mut pending = vec![Step::Tag(start)];
        let mut visited = HashSet::new();
        let mut seen_members = HashSet::new();
        let mut members = Vec::new();
        let mut add = |member| {
            if seen_members.insert(member) {
                members.push(member);
            }
        };
        while let Some(step) = pending.pop() {
            #[cfg(test)]
            super::work_budget::check_step();
            match step {
                Step::Member(member) => add(member),
                Step::Tag(tag) if !ancestors.contains(&tag) && visited.insert(tag) => {
                    if self.component_of[tag] != self.id {
                        self.resolved[tag]
                            .iter()
                            .map(String::as_str)
                            .for_each(&mut add);
                    } else if self.removes[tag] {
                        if let Some(members) = built.get(&tag) {
                            members.iter().map(String::as_str).for_each(&mut add);
                        }
                    } else {
                        pending.extend(self.layers[tag].0.iter().rev().filter_map(|(entry, _)| {
                            match entry.strip_prefix('#') {
                                Some(name) => self.index.get(name).copied().map(Step::Tag),
                                None => Some(Step::Member(entry)),
                            }
                        }));
                    }
                }
                Step::Tag(_) => {}
            }
        }
        members.into_iter().map(str::to_owned).collect()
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
    let order = postorder(0..dependencies.len(), dependencies, |tag, _| {
        !std::mem::replace(&mut seen[tag], true)
    });
    let mut component_of = vec![usize::MAX; dependencies.len()];
    let mut components = Vec::new();
    for root in order.into_iter().rev() {
        if component_of[root] != usize::MAX {
            continue;
        }
        let component = postorder([root], &dependents, |tag, _| {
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
    mut enter: impl FnMut(usize, Option<usize>) -> bool,
) -> Vec<usize> {
    enum Step {
        Enter(usize, Option<usize>),
        Exit(usize),
    }

    let mut order = Vec::new();
    let mut pending = Vec::new();
    for root in roots {
        pending.push(Step::Enter(root, None));
        while let Some(step) = pending.pop() {
            #[cfg(test)]
            super::work_budget::check_step();
            match step {
                Step::Enter(tag, parent) if enter(tag, parent) => {
                    pending.push(Step::Exit(tag));
                    pending.extend(
                        edges[tag]
                            .iter()
                            .rev()
                            .map(|&child| Step::Enter(child, Some(tag))),
                    );
                }
                Step::Exit(tag) => order.push(tag),
                Step::Enter(..) => {}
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

        let resolved = work_budget::with_limit(10_000, || TagLayers::resolve_all(tags.clone()));
        for tag in 0..9 {
            let name = format!("test:cycle/{tag}");
            assert_eq!(resolved[&name], ["minecraft:stick", "minecraft:dirt"]);
            tags.get_mut(&name)
                .unwrap()
                .push(&json!({"remove": ["dirt"]}));
        }

        let resolved = work_budget::with_limit(10_000, || TagLayers::resolve_all(tags));
        for tag in 0..9 {
            assert_eq!(resolved[&format!("test:cycle/{tag}")], ["minecraft:stick"]);
        }
    }
}
