//! Compares `path` with a search that lists every path and every route.

mod common;

use common::documents::{dataset, document, relationship, resolved};
use proptest::prelude::*;
use proptest::sample::{Index, select};
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use semaform_expr::{
    Crossing, CrossingKind, DatasetId, PathError, RelationshipId, ResolvedModel, Step, UniqueBy,
};

/// A model as it is meant, from which the document and the expected answers are made.
#[derive(Clone, Debug)]
struct Graph {
    keys: Vec<Vec<&'static [&'static str]>>,
    links: Vec<Link>,
}

#[derive(Clone, Debug)]
struct Link {
    /// Stays the same when the relationships are shuffled.
    name: String,
    ends: [usize; 2],
    columns: &'static [&'static str],
    cardinality: Option<&'static str>,
}

/// One crossing: the position of the relationship, its ends, and what kind it is.
type Move = (usize, usize, usize, Kind);

/// Like [`CrossingKind`], which only the crate itself can construct.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Step,
    OneByKey { opposite: UniqueBy },
    MayMatchSeveral,
}

impl From<CrossingKind> for Kind {
    fn from(kind: CrossingKind) -> Self {
        match kind {
            CrossingKind::Step => Self::Step,
            CrossingKind::OneByKey { opposite, .. } => Self::OneByKey { opposite },
            CrossingKind::MayMatchSeveral => Self::MayMatchSeveral,
            other => panic!("{other:?} is not known here"),
        }
    }
}

fn graphs() -> impl Strategy<Value = Graph> {
    let key = select(vec![&["k"][..], &["m"], &["k", "m"], &["m", "k"]]);
    let keys = prop::collection::vec(prop::collection::vec(key, 0..=2), 2..=6);
    let columns = select(vec![&["k"][..], &["k"], &["m", "k"]]);
    let cardinality = select(vec![
        None,
        None,
        Some("ManyToOne"),
        Some("OneToMany"),
        Some("OneToOne"),
    ]);
    let link = (any::<Index>(), any::<Index>(), columns, cardinality);
    (keys, prop::collection::vec(link, 0..=8)).prop_map(|(keys, links)| {
        let links = links.into_iter().enumerate();
        let links = links.map(|(at, (from, to, columns, cardinality))| Link {
            name: format!("r{at}"),
            ends: [from.index(keys.len()), to.index(keys.len())],
            columns,
            cardinality,
        });
        Graph {
            links: links.collect(),
            keys,
        }
    })
}

impl Graph {
    fn document(&self) -> String {
        let datasets = self.keys.iter().enumerate().map(|(at, keys)| {
            let keys: Vec<_> = keys
                .iter()
                .map(|key| format!("[{}]", key.join(", ")))
                .collect();
            let keys = match &*keys {
                [] => String::new(),
                [first, rest @ ..] => {
                    let rest = rest.join(", ");
                    let rest = if rest.is_empty() {
                        rest
                    } else {
                        format!(", unique_keys: [{rest}]")
                    };
                    format!(", primary_key: {first}{rest}")
                }
            };
            dataset(&format!("d{at}"), &["k", "m"], &keys)
        });
        let links = self.links.iter().map(|link| {
            let [from, to] = link.ends.map(|at| format!("d{at}"));
            let columns = link.columns.join(", ");
            let more = link.cardinality.map(|it| format!(", cardinality: {it}"));
            let more = more.unwrap_or_default();
            relationship(&link.name, (&from, &columns), (&to, &columns), &more)
        });
        document(&datasets.collect::<Vec<_>>(), &links.collect::<Vec<_>>())
    }

    /// What supports that at most one row of this dataset matches.
    fn support(&self, link: &Link, end: usize) -> UniqueBy {
        let has_key = |key: &&[&str]| key.iter().all(|field| link.columns.contains(field));
        if self.keys[end].iter().any(has_key) {
            UniqueBy::DeclaredKey
        } else if link.cardinality.is_some() {
            UniqueBy::DeclaredCardinality
        } else {
            UniqueBy::DefaultCardinality
        }
    }

    /// Everything that can be crossed from a dataset.
    fn moves(&self, at: usize) -> Vec<Move> {
        let mut moves = Vec::new();
        for (position, link) in self.links.iter().enumerate() {
            let [from, to] = link.ends;
            let cardinality = link.cardinality.unwrap_or("ManyToOne");
            for (start, end, one_way) in [(from, to, "ManyToOne"), (to, from, "OneToMany")] {
                if start != at || start == end {
                    continue;
                }
                let kind = if cardinality == one_way || cardinality == "OneToOne" {
                    Kind::Step
                } else if self.support(link, end) == UniqueBy::DeclaredKey {
                    let opposite = self.support(link, start);
                    Kind::OneByKey { opposite }
                } else {
                    Kind::MayMatchSeveral
                };
                moves.push((position, start, end, kind));
            }
        }
        moves
    }

    /// Every way from the end of `so_far` to a dataset that visits none twice.
    fn routes(&self, at: usize, to: usize, so_far: &mut Vec<Move>, found: &mut Vec<Vec<Move>>) {
        if at == to {
            found.push(so_far.clone());
            return;
        }
        for step in self.moves(at) {
            let is_visited = so_far.iter().any(|it| it.1 == step.2);
            if !is_visited {
                so_far.push(step);
                self.routes(step.2, to, so_far, found);
                so_far.pop();
            }
        }
    }

    fn expected(&self, from: usize, to: usize) -> Answer {
        let mut routes = Vec::new();
        self.routes(from, to, &mut Vec::new(), &mut routes);
        let is_path = |route: &&Vec<Move>| route.iter().all(|it| it.3 == Kind::Step);
        let mut paths: Vec<_> = routes.iter().filter(is_path).cloned().collect();
        paths.sort_by_key(|path| (path.len(), positions(path)));
        match &*paths {
            [] => {
                let best = routes.into_iter().min_by_key(|route| {
                    let (several, one) = costs(route.iter().map(|it| it.3));
                    (several, one, route.len(), positions(route))
                });
                best.map_or(Answer::Unconnected, Answer::WrongDirection)
            }
            [only] => Answer::Path(only.clone()),
            [first, others @ ..] => second_path(first, others),
        }
    }
}

fn positions(route: &[Move]) -> Vec<usize> {
    route.iter().map(|it| it.0).collect()
}

/// How many crossings can match several rows, and how many only a key limits to one.
fn costs(kinds: impl Iterator<Item = Kind> + Clone) -> (usize, usize) {
    let several = kinds.clone().filter(|it| *it == Kind::MayMatchSeveral);
    let one = kinds.filter(|it| matches!(it, Kind::OneByKey { .. }));
    (several.count(), one.count())
}

/// Among the paths that part from the first one earliest, and that follow it as soon as
/// they are back on it, the one with the shortest way in between.
fn second_path(first: &[Move], others: &[Vec<Move>]) -> Answer {
    let shared = |path: &[Move]| first.iter().zip(path).take_while(|(a, b)| a == b).count();
    let earliest = others
        .iter()
        .map(|path| shared(path))
        .min()
        .expect("another path");
    let mut found = Vec::new();
    for path in others.iter().filter(|path| shared(path) == earliest) {
        let place = |id| first.iter().position(|it| it.2 == id);
        let stretch = &path[earliest..];
        let back = stretch
            .iter()
            .position(|it| place(it.2).is_some())
            .expect("the end");
        let (stretch, rest) = stretch.split_at(back + 1);
        let meets_at = stretch[back].2;
        if rest == &first[place(meets_at).expect("it is there") + 1..] {
            found.push((stretch.len(), positions(stretch), path, meets_at));
        }
    }
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let (_, _, second, meets_at) = found.first().expect("one that follows it");
    Answer::Ambiguous {
        first: first.to_vec(),
        second: second.to_vec(),
        parts_at: first[earliest].1,
        meets_at: *meets_at,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Answer {
    Path(Vec<Move>),
    Ambiguous {
        first: Vec<Move>,
        second: Vec<Move>,
        parts_at: usize,
        meets_at: usize,
    },
    WrongDirection(Vec<Move>),
    Unconnected,
}

fn actual(model: &ResolvedModel, from: usize, to: usize) -> Answer {
    let datasets: Vec<_> = model.datasets().collect();
    let relationships: Vec<_> = model.relationships().collect();
    let dataset = |id: DatasetId| datasets.iter().position(|it| *it == id).expect("a dataset");
    let position = |id: RelationshipId| relationships.iter().position(|it| *it == id).expect("it");
    let steps = |steps: &[Step]| -> Vec<Move> {
        let steps = steps.iter();
        steps
            .map(|it| {
                (
                    position(it.relationship),
                    dataset(it.from),
                    dataset(it.to),
                    Kind::Step,
                )
            })
            .collect()
    };
    let crossing = |it: &Crossing| {
        (
            position(it.relationship),
            dataset(it.from),
            dataset(it.to),
            it.kind.into(),
        )
    };
    match model.path(datasets[from], datasets[to]) {
        Ok(path) => Answer::Path(steps(path.steps())),
        Err(PathError::Ambiguous(found)) => Answer::Ambiguous {
            first: steps(found.first.steps()),
            second: steps(found.second.steps()),
            parts_at: dataset(found.parts_at),
            meets_at: dataset(found.meets_at),
        },
        Err(PathError::WrongDirection { route, .. }) => {
            Answer::WrongDirection(route.iter().map(crossing).collect())
        }
        Err(PathError::Unconnected { .. }) => Answer::Unconnected,
        Err(other) => panic!("{other}"),
    }
}

/// Each step as the relationship's name, where it goes, and what supports it.
fn supports(graph: &Graph, model: &ResolvedModel) -> Vec<(String, usize, UniqueBy)> {
    let datasets: Vec<_> = model.datasets().collect();
    let mut all = Vec::new();
    for (at, id) in datasets.iter().enumerate() {
        for step in model.steps_from(*id).expect("its steps") {
            let to = datasets
                .iter()
                .position(|it| *it == step.to)
                .expect("a dataset");
            let relationship = model.relationship(step.relationship).expect("it");
            let name = &relationship.name().value;
            let link = graph.links.iter().find(|it| it.name == *name).expect("it");
            assert_eq!(step.unique_by, graph.support(link, to));
            assert!(link.ends.contains(&at) && link.ends.contains(&to));
            all.push((name.clone(), to, step.unique_by));
        }
    }
    all.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    all
}

/// The parts of an answer that the order of the document cannot change.
fn without_ties(answer: &Answer) -> (&'static str, usize, (usize, usize)) {
    match answer {
        Answer::Path(steps) => ("path", steps.len(), (0, 0)),
        Answer::Ambiguous { first, .. } => ("ambiguous", first.len(), (0, 0)),
        Answer::WrongDirection(route) => {
            ("wrong way", route.len(), costs(route.iter().map(|it| it.3)))
        }
        Answer::Unconnected => ("unconnected", 0, (0, 0)),
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 1_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn path_agrees_with_every_path(graph in graphs()) {
        let model = resolved(&graph.document());
        supports(&graph, &model);
        for from in 0..graph.keys.len() {
            for to in 0..graph.keys.len() {
                let expected = graph.expected(from, to);
                prop_assert_eq!(actual(&model, from, to), expected, "d{} to d{}", from, to);
            }
        }
    }

    #[test]
    fn reordering_changes_only_ties(
        (graph, shuffled) in graphs().prop_flat_map(|graph| {
            let links = Just(graph.links.clone()).prop_shuffle();
            (Just(graph), links)
        }),
    ) {
        let other = Graph { links: shuffled, keys: graph.keys.clone() };
        let (first, second) = (resolved(&graph.document()), resolved(&other.document()));
        prop_assert_eq!(supports(&graph, &first), supports(&other, &second));
        for from in 0..graph.keys.len() {
            for to in 0..graph.keys.len() {
                let (one, two) = (actual(&first, from, to), actual(&second, from, to));
                prop_assert_eq!(without_ties(&one), without_ties(&two));
                prop_assert_eq!(two, other.expected(from, to));
            }
        }
    }
}

/// The comparison is worth little for a result that random models rarely have.
#[test]
fn random_models_have_every_result() {
    let mut runner = TestRunner::deterministic();
    let mut counts = std::collections::BTreeMap::new();
    for _ in 0..300 {
        let graph = graphs().new_tree(&mut runner).expect("a model").current();
        for from in 0..graph.keys.len() {
            for to in (0..graph.keys.len()).filter(|to| *to != from) {
                let answer = graph.expected(from, to);
                let is_long = match &answer {
                    Answer::Ambiguous { first, second, .. } => first.len() > 1 && second.len() > 2,
                    Answer::Path(steps) | Answer::WrongDirection(steps) => steps.len() > 2,
                    Answer::Unconnected => false,
                };
                *counts
                    .entry((without_ties(&answer).0, is_long))
                    .or_insert(0) += 1;
            }
        }
    }
    let rarest = counts.values().min().copied().unwrap_or(0);
    assert!(counts.len() == 7 && rarest >= 50, "{counts:?}");
}
