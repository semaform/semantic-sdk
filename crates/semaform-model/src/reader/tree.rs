//! The positioned tree both readers produce.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use super::Read;
use super::scalar::Agreement;
use super::source_map::ScalarSourceMap;
use crate::diagnostic::{Code, Diagnostic, Sink, excerpt};
use crate::limits::LoadLimits;
use crate::span::{Span, Spanned};

/// A shared node. YAML aliases point at the anchored node itself.
pub(crate) type NodeRef = Rc<Node>;

#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) kind: NodeKind,
    pub(crate) span: Span,
    pub(crate) weight: Weight,
}

#[derive(Debug)]
pub(crate) enum NodeKind {
    Null,
    Bool {
        value: bool,
        agreement: Agreement,
    },
    /// A number as written.
    Number {
        text: String,
        agreement: Agreement,
    },
    Str(Text),
    Seq(Vec<NodeRef>),
    Map {
        entries: Vec<Entry>,
        /// A key that could be any other was dropped, so any key may be missing.
        incomplete: bool,
        /// Keys that had more than one value. Only the first is kept.
        repeated: HashSet<Arc<str>>,
    },
    /// Already reported. Later stages stay silent about it.
    Invalid,
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) key: Spanned<Arc<str>>,
    pub(crate) value: NodeRef,
}

#[derive(Clone, Debug)]
pub(crate) struct Text {
    pub(crate) value: Arc<str>,
    pub(crate) style: ScalarStyle,
    pub(crate) agreement: Agreement,
    pub(crate) map: ScalarSourceMap,
}

/// How a scalar was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ScalarStyle {
    /// YAML without quotes.
    Plain,
    SingleQuoted,
    DoubleQuoted,
    /// YAML `|` block.
    Literal,
    /// YAML `>` block.
    Folded,
    /// JSON string.
    Json,
}

/// The size of a node after aliases are expanded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Weight {
    /// Values and keys, including this one.
    pub(crate) nodes: u64,
    /// Bytes of scalar and key text.
    pub(crate) bytes: u64,
    /// Levels of collections, including this one.
    pub(crate) height: usize,
}

impl Weight {
    pub(crate) fn scalar(text: &str) -> Self {
        Self {
            nodes: 1,
            bytes: text.len() as u64,
            height: 0,
        }
    }

    pub(crate) const COLLECTION: Self = Self {
        nodes: 1,
        bytes: 0,
        height: 1,
    };

    /// A collection holding `children`. The sums cannot overflow, because the
    /// budget has already accepted every part with checked arithmetic.
    fn of(children: impl Iterator<Item = Self>) -> Self {
        children.fold(Self::COLLECTION, |total, child| Self {
            nodes: total.nodes.saturating_add(child.nodes),
            bytes: total.bytes.saturating_add(child.bytes),
            height: total.height.max(child.height.saturating_add(1)),
        })
    }
}

impl Node {
    pub(crate) fn scalar(kind: NodeKind, span: Span, text: &str) -> NodeRef {
        Rc::new(Self {
            kind,
            span,
            weight: Weight::scalar(text),
        })
    }

    pub(crate) fn seq(items: Vec<NodeRef>, span: Span) -> NodeRef {
        let weight = Weight::of(items.iter().map(|item| item.weight));
        Rc::new(Self {
            kind: NodeKind::Seq(items),
            span,
            weight,
        })
    }

    /// The entries of a mapping, or nothing for any other node.
    pub(crate) fn entries(&self) -> &[Entry] {
        match &self.kind {
            NodeKind::Map { entries, .. } => entries,
            _ => &[],
        }
    }
}

/// Collects a mapping's entries, reporting repeated keys.
#[derive(Default)]
pub(crate) struct MapBuilder {
    entries: Vec<Entry>,
    seen: HashMap<Arc<str>, Span>,
    repeated: HashSet<Arc<str>>,
    pub(crate) incomplete: bool,
}

impl MapBuilder {
    pub(crate) fn insert(&mut self, key: Spanned<Arc<str>>, value: NodeRef, sink: &mut Sink) {
        if let Some(first) = self.seen.get(&key.value) {
            let message = format!("key `{}` is repeated", excerpt(&key.value));
            sink.push(
                Diagnostic::error(Code::DuplicateKey, key.span, message)
                    .related(*first, "first used here"),
            );
            self.repeated.insert(key.value);
            return;
        }
        self.seen.insert(key.value.clone(), key.span);
        self.entries.push(Entry { key, value });
    }

    pub(crate) fn finish(self, span: Span) -> NodeRef {
        let weight = Weight::of(
            self.entries
                .iter()
                .flat_map(|entry| [Weight::scalar(&entry.key.value), entry.value.weight]),
        );
        Rc::new(Node {
            kind: NodeKind::Map {
                entries: self.entries,
                incomplete: self.incomplete,
                repeated: self.repeated,
            },
            span,
            weight,
        })
    }
}

pub(crate) fn too_deep(span: Span, limits: &LoadLimits) -> Diagnostic {
    let message = format!("nested more than {} levels deep", limits.max_depth());
    Diagnostic::error(Code::TooDeep, span, message)
}

pub(crate) fn out_of_range(span: Span, text: &str) -> Diagnostic {
    let message = format!("the number `{}` is out of range", excerpt(text));
    Diagnostic::error(Code::NumberOutOfRange, span, message)
}

/// Tracks the expanded size of the document against the limits.
pub(crate) struct Budget {
    limits: LoadLimits,
    nodes: u64,
    bytes: u64,
}

impl Budget {
    pub(crate) fn new(limits: &LoadLimits) -> Self {
        Self {
            limits: *limits,
            nodes: 0,
            bytes: 0,
        }
    }

    pub(crate) fn max_depth(&self) -> usize {
        self.limits.max_depth()
    }

    pub(crate) fn nodes_left(&self) -> u64 {
        self.limits.max_nodes().saturating_sub(self.nodes)
    }

    pub(crate) fn too_deep(&self, span: Span) -> Diagnostic {
        too_deep(span, &self.limits)
    }

    pub(crate) fn too_many_nodes(&self, span: Span) -> Diagnostic {
        let message = format!("more than {} values and keys", self.limits.max_nodes());
        Diagnostic::error(Code::TooManyNodes, span, message)
    }

    /// Accounts for a node inside `depth` open collections, before it is built.
    pub(crate) fn charge(&mut self, weight: Weight, depth: usize, span: Span) -> Read<()> {
        let max_depth = self.limits.max_depth();
        if depth
            .checked_add(weight.height)
            .is_none_or(|depth| depth > max_depth)
        {
            return Err(too_deep(span, &self.limits).into());
        }
        let max_nodes = self.limits.max_nodes();
        match self.nodes.checked_add(weight.nodes) {
            Some(nodes) if nodes <= max_nodes => self.nodes = nodes,
            _ => return Err(self.too_many_nodes(span).into()),
        }
        let max_bytes = self.limits.max_scalar_bytes();
        match self.bytes.checked_add(weight.bytes) {
            Some(bytes) if bytes <= max_bytes => self.bytes = bytes,
            _ => {
                let message = format!("more than {max_bytes} bytes of text");
                return Err(Diagnostic::error(Code::TooManyBytes, span, message).into());
            }
        }
        Ok(())
    }
}
