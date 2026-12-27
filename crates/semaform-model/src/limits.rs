//! Limits that keep hostile or mistaken input from exhausting memory or stack.

use std::num::NonZeroUsize;

const MAX_DEPTH: usize = 128;
const MAX_INPUT_BYTES: usize = 1 << 30;
const DEFAULT_DIAGNOSTICS: NonZeroUsize = NonZeroUsize::new(1_000).unwrap();

/// Options for loading a document.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct LoadOptions {
    pub limits: LoadLimits,
}

impl LoadOptions {
    /// Default options with these limits.
    #[must_use]
    pub fn with_limits(limits: LoadLimits) -> Self {
        Self { limits }
    }
}

/// Limits applied while loading a document.
#[derive(Clone, Copy, Debug)]
pub struct LoadLimits {
    max_input_bytes: usize,
    max_depth: usize,
    max_nodes: u64,
    max_scalar_bytes: u64,
    max_errors: NonZeroUsize,
    max_warnings: usize,
}

impl Default for LoadLimits {
    fn default() -> Self {
        Self {
            max_input_bytes: 16 * 1024 * 1024,
            max_depth: MAX_DEPTH,
            max_nodes: 1_000_000,
            max_scalar_bytes: 64 * 1024 * 1024,
            max_errors: DEFAULT_DIAGNOSTICS,
            max_warnings: DEFAULT_DIAGNOSTICS.get(),
        }
    }
}

impl LoadLimits {
    /// Largest accepted document, in bytes.
    #[must_use]
    pub fn max_input_bytes(&self) -> usize {
        self.max_input_bytes
    }

    /// Deepest accepted nesting, counting through aliases.
    #[must_use]
    pub fn max_depth(&self) -> usize {
        self.max_depth
    }

    /// Most values and keys accepted, counted after alias expansion.
    #[must_use]
    pub fn max_nodes(&self) -> u64 {
        self.max_nodes
    }

    /// Most scalar text accepted, in bytes, counted after alias expansion.
    #[must_use]
    pub fn max_scalar_bytes(&self) -> u64 {
        self.max_scalar_bytes
    }

    /// Most errors kept in a report. Further errors are only counted.
    #[must_use]
    pub fn max_errors(&self) -> NonZeroUsize {
        self.max_errors
    }

    /// Most warnings kept in a report. Further warnings are only counted.
    #[must_use]
    pub fn max_warnings(&self) -> usize {
        self.max_warnings
    }

    /// Sets the document size limit, at most 1 GiB.
    #[must_use]
    pub fn with_max_input_bytes(mut self, value: usize) -> Self {
        self.max_input_bytes = value.min(MAX_INPUT_BYTES);
        self
    }

    /// Sets the nesting limit. It is kept between 1 and 128, so that recursion
    /// stays within a normal stack.
    #[must_use]
    pub fn with_max_depth(mut self, value: usize) -> Self {
        self.max_depth = value.clamp(1, MAX_DEPTH);
        self
    }

    #[must_use]
    pub fn with_max_nodes(mut self, value: u64) -> Self {
        self.max_nodes = value;
        self
    }

    #[must_use]
    pub fn with_max_scalar_bytes(mut self, value: u64) -> Self {
        self.max_scalar_bytes = value;
        self
    }

    #[must_use]
    pub fn with_max_errors(mut self, value: NonZeroUsize) -> Self {
        self.max_errors = value;
        self
    }

    #[must_use]
    pub fn with_max_warnings(mut self, value: usize) -> Self {
        self.max_warnings = value;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_design() {
        let limits = LoadLimits::default();
        assert_eq!(limits.max_input_bytes(), 16 * 1024 * 1024);
        assert_eq!(limits.max_depth(), 128);
        assert_eq!(limits.max_nodes(), 1_000_000);
        assert_eq!(limits.max_scalar_bytes(), 64 * 1024 * 1024);
        assert_eq!(limits.max_errors().get(), 1_000);
        assert_eq!(limits.max_warnings(), 1_000);
    }

    #[test]
    fn unsafe_limits_are_clamped() {
        let limits = LoadLimits::default();
        assert_eq!(limits.with_max_depth(usize::MAX).max_depth(), 128);
        assert_eq!(limits.with_max_depth(0).max_depth(), 1);
        assert_eq!(
            limits.with_max_input_bytes(usize::MAX).max_input_bytes(),
            1 << 30
        );
    }
}
