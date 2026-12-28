//! Finding the one path between two datasets, or why there is not exactly one.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use super::ids::{DatasetId, RelationshipId};
use super::joins::{Direction, Link};
use super::resolved::{ResolvedModel, Step, UniqueBy};

/// The one way to get from a dataset to another by [`Step`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinPath {
    from: DatasetId,
    to: DatasetId,
    steps: Vec<Step>,
}

impl JoinPath {
    #[must_use]
    pub fn from(&self) -> DatasetId {
        self.from
    }

    #[must_use]
    pub fn to(&self) -> DatasetId {
        self.to
    }

    /// Each step starts where the one before it ends. Empty from a dataset to itself.
    #[must_use]
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }
}

/// Why there is not exactly one path between two datasets.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PathError {
    /// A dataset is from another resolved model.
    UnknownId,
    /// There are several.
    Ambiguous(Box<Ambiguity>),
    /// There is none, but relationships connect the datasets if some are crossed in a
    /// direction that their cardinality does not allow.
    #[non_exhaustive]
    WrongDirection {
        /// Such a connection, with as few crossings that can match several rows as possible.
        route: Vec<Crossing>,
    },
    /// No relationships connect the datasets.
    #[non_exhaustive]
    Unconnected { from: DatasetId, to: DatasetId },
}

/// Two paths between the same datasets. There can be more.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ambiguity {
    /// A shortest path.
    pub first: JoinPath,
    /// The same path, but for one stretch between `parts_at` and `meets_at`.
    pub second: JoinPath,
    /// The last dataset before the paths part.
    pub parts_at: DatasetId,
    /// The first dataset where they meet again.
    pub meets_at: DatasetId,
}

/// A relationship in either direction.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Crossing {
    pub relationship: RelationshipId,
    /// Where the crossing starts, which may be the relationship's `to`.
    pub from: DatasetId,
    pub to: DatasetId,
    pub kind: CrossingKind,
}

/// What a crossing does with rows.
///
/// There may be more kinds later. Take one that you do not know for one that can match
/// several rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CrossingKind {
    /// It is a [`Step`].
    Step,
    /// The cardinality does not allow it, but the columns where it ends include a declared
    /// key, so a row matches at most one row.
    #[non_exhaustive]
    OneByKey {
        /// What supports the other direction, which is a step.
        opposite: UniqueBy,
    },
    /// The cardinality does not allow it, and a row can match several rows.
    MayMatchSeveral,
}

impl ResolvedModel {
    /// The one path between two datasets, over steps only and without passing a dataset
    /// twice.
    ///
    /// Two paths are ambiguous even if one is shorter, as in the specification. A path from
    /// a dataset to itself is empty.
    ///
    /// # Errors
    ///
    /// Returns why there is no path, or two of them if there are several.
    pub fn path(&self, from: DatasetId, to: DatasetId) -> Result<JoinPath, PathError> {
        if self.steps_from(from).is_none() || self.steps_from(to).is_none() {
            return Err(PathError::UnknownId);
        }
        if from == to {
            let steps = Vec::new();
            return Ok(JoinPath { from, to, steps });
        }
        let steps = &self.joins().steps;
        let Some(first) = shortest(steps, from, to) else {
            return Err(match route(&self.joins().links, steps.len(), from, to) {
                Some(route) => PathError::WrongDirection { route },
                None => PathError::Unconnected { from, to },
            });
        };
        let path = |steps: &[&Step]| JoinPath {
            from,
            to,
            steps: steps.iter().map(|&step| step.clone()).collect(),
        };
        let Some(detour) = detour(steps, &first) else {
            return Ok(path(&first));
        };
        let before = first.iter().take(detour.leaves_after);
        let after = first.iter().skip(detour.meets_after);
        let second: Vec<_> = before.chain(&detour.steps).chain(after).copied().collect();
        Err(PathError::Ambiguous(Box::new(Ambiguity {
            first: path(&first),
            second: path(&second),
            parts_at: detour.parts_at,
            meets_at: detour.meets_at,
        })))
    }
}

/// How a search first reached each dataset.
struct Reached<'a>(Vec<Option<&'a Step>>);

impl<'a> Reached<'a> {
    fn new(datasets: usize) -> Self {
        Self(vec![None; datasets])
    }

    /// Whether this is the first step to its end.
    fn insert(&mut self, step: &'a Step) -> bool {
        match self.0.get_mut(step.to.index) {
            Some(place @ None) => {
                *place = Some(step);
                true
            }
            _ => false,
        }
    }

    /// The steps that led from one dataset to another.
    fn way(&self, from: DatasetId, to: DatasetId) -> Vec<&'a Step> {
        let mut way = Vec::new();
        let mut at = to;
        while at != from
            && let Some(Some(step)) = self.0.get(at.index)
        {
            way.push(*step);
            at = step.from;
        }
        way.reverse();
        way
    }
}

/// Among the shortest paths, the one whose relationships come first in the document.
///
/// Searching breadth first over steps in the order of the document meets the paths of each
/// length in that order, so the first one found is it.
fn shortest(steps: &[Vec<Step>], from: DatasetId, to: DatasetId) -> Option<Vec<&Step>> {
    let mut reached = Reached::new(steps.len());
    let mut queue = VecDeque::from([from]);
    while let Some(at) = queue.pop_front() {
        if at == to {
            return Some(reached.way(from, to));
        }
        for step in steps.get(at.index).into_iter().flatten() {
            if step.to != from && reached.insert(step) {
                queue.push_back(step.to);
            }
        }
    }
    None
}

/// Another way between two datasets of a path.
struct Detour<'a> {
    /// How many steps of the path come before it.
    leaves_after: usize,
    /// How many steps of the path come before the dataset where it ends.
    meets_after: usize,
    parts_at: DatasetId,
    meets_at: DatasetId,
    steps: Vec<&'a Step>,
}

/// The shortest detour from the earliest dataset that has one. Without one, the path is the
/// only path: any other has a detour where it first differs.
fn detour<'a>(steps: &'a [Vec<Step>], path: &[&'a Step]) -> Option<Detour<'a>> {
    // How many steps of the path come before each of its datasets.
    let mut places = vec![None; steps.len()];
    let starts = path.first().map(|step| step.from);
    for (place, id) in starts
        .into_iter()
        .chain(path.iter().map(|it| it.to))
        .enumerate()
    {
        if let Some(slot) = places.get_mut(id.index) {
            *slot = Some(place);
        }
    }
    // Shared by all searches. If one of them has been to a dataset and found no way back to
    // the path further on, a later one, which has less of the path ahead, will not either.
    let mut reached = Reached::new(steps.len());
    let mut queue = VecDeque::new();
    for (leaves_after, own) in path.iter().enumerate() {
        queue.push_back(own.from);
        while let Some(at) = queue.pop_front() {
            for step in steps.get(at.index).into_iter().flatten() {
                match places.get(step.to.index).copied().flatten() {
                    Some(meets_after) => {
                        if meets_after > leaves_after && step.relationship != own.relationship {
                            let mut way = reached.way(own.from, at);
                            way.push(step);
                            return Some(Detour {
                                leaves_after,
                                meets_after,
                                parts_at: own.from,
                                meets_at: step.to,
                                steps: way,
                            });
                        }
                    }
                    None => {
                        if reached.insert(step) {
                            queue.push_back(step.to);
                        }
                    }
                }
            }
        }
    }
    None
}

/// What a route costs: crossings that can match several rows, crossings that only a key
/// limits to one row, and all crossings. Compared in this order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Cost(usize, usize, usize);

impl Cost {
    fn and(self, kind: CrossingKind) -> Self {
        let Self(several, one_by_key, all) = self;
        match kind {
            CrossingKind::Step => Self(several, one_by_key, all + 1),
            CrossingKind::OneByKey { .. } => Self(several, one_by_key + 1, all + 1),
            CrossingKind::MayMatchSeveral => Self(several + 1, one_by_key, all + 1),
        }
    }
}

fn kind(direction: &Direction, opposite: &Direction) -> CrossingKind {
    match direction.step.unique_by {
        _ if direction.is_allowed => CrossingKind::Step,
        UniqueBy::DeclaredKey => CrossingKind::OneByKey {
            opposite: opposite.step.unique_by,
        },
        _ => CrossingKind::MayMatchSeveral,
    }
}

/// The cheapest route over relationships in any direction. Among equally cheap ones, the
/// one whose relationships come first in the document.
fn route(links: &[Link], datasets: usize, from: DatasetId, to: DatasetId) -> Option<Vec<Crossing>> {
    // For each dataset, what starts there, each with its opposite, in document order.
    let mut leaving = vec![Vec::new(); datasets];
    for link in links {
        let [forward, backward] = link.directions();
        for (direction, opposite) in [(forward, backward), (backward, forward)] {
            if let Some(leaving) = leaving.get_mut(direction.step.from.index) {
                leaving.push((direction, opposite));
            }
        }
    }
    let leaving = |id: DatasetId| leaving.get(id.index).into_iter().flatten();

    // The least cost from each dataset to the end, found backwards from there.
    let mut costs = vec![None; datasets];
    let mut queue = BinaryHeap::from([Reverse((Cost(0, 0, 0), to))]);
    if let Some(cost) = costs.get_mut(to.index) {
        *cost = Some(Cost(0, 0, 0));
    }
    while let Some(Reverse((cost, at))) = queue.pop() {
        if at == from {
            break;
        }
        if costs.get(at.index).copied().flatten() != Some(cost) {
            continue; // A cheaper way was found since.
        }
        for (away, towards) in leaving(at) {
            // The route goes towards `at`. The other direction can cost something else.
            let cost = cost.and(kind(towards, away));
            let start = towards.step.from;
            if let Some(known) = costs.get_mut(start.index)
                && known.is_none_or(|known| cost < known)
            {
                *known = Some(cost);
                queue.push(Reverse((cost, start)));
            }
        }
    }

    let mut route = Vec::new();
    let mut at = from;
    while at != to {
        let cost = costs.get(at.index).copied().flatten()?;
        // Every crossing costs something, so this comes closer to the end each time.
        let (direction, kind) = leaving(at).find_map(|(direction, opposite)| {
            let kind = kind(direction, opposite);
            let rest = costs.get(direction.step.to.index).copied().flatten()?;
            (rest.and(kind) == cost).then_some((direction, kind))
        })?;
        route.push(Crossing {
            relationship: direction.step.relationship,
            from: at,
            to: direction.step.to,
            kind,
        });
        at = direction.step.to;
    }
    Some(route)
}
