//! Reads text into a positioned tree.

mod json;
pub(crate) mod scalar;
pub(crate) mod source_map;
pub(crate) mod tree;

use crate::diagnostic::{Code, Diagnostic, Sink};
use crate::limits::LoadLimits;
use crate::span::LineIndex;
use tree::NodeRef;

/// A result whose error leaves no usable tree.
type Read<T> = Result<T, Box<Diagnostic>>;

/// The syntax of a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    Yaml,
    Json,
}

/// Reads one document. Returns `None` after reporting a problem that leaves no
/// usable tree.
pub(crate) fn read(
    text: &str,
    format: Format,
    limits: &LoadLimits,
    sink: &mut Sink,
) -> Option<NodeRef> {
    if text.len() > limits.max_input_bytes() {
        sink.push(too_large(limits));
        return None;
    }
    let index = LineIndex::new(text);
    let result = match format {
        Format::Yaml => Err(Diagnostic::without_span(Code::Syntax, "not supported yet").into()),
        Format::Json => json::read(text, &index, limits, sink),
    };
    result.map_err(|fatal| sink.push(*fatal)).ok()
}

pub(crate) fn too_large(limits: &LoadLimits) -> Diagnostic {
    let message = format!("larger than {} bytes", limits.max_input_bytes());
    Diagnostic::without_span(Code::InputTooLarge, message)
}
