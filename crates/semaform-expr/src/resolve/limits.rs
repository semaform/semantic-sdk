use std::num::NonZeroUsize;

/// Limits applied while resolving a model.
#[derive(Clone, Copy, Debug)]
pub struct ResolveLimits {
    max_tokens: usize,
    max_key_lookups: usize,
    max_errors: NonZeroUsize,
    max_warnings: usize,
}

impl Default for ResolveLimits {
    /// 1,000,000 tokens, 10,000,000 key lookups, 1,000 errors and 1,000 warnings.
    fn default() -> Self {
        const THOUSAND: NonZeroUsize = NonZeroUsize::new(1_000).unwrap();
        Self {
            max_tokens: 1_000_000,
            max_key_lookups: 10_000_000,
            max_errors: THOUSAND,
            max_warnings: 1_000,
        }
    }
}

impl ResolveLimits {
    /// Most tokens accepted in all portable expressions of a model together. The memory
    /// that a resolved model takes grows with them.
    #[must_use]
    pub fn max_tokens(&self) -> usize {
        self.max_tokens
    }

    /// Most lookups accepted to find which relationships have a key. Each looks for one
    /// field of a key among the columns of one side of a relationship.
    #[must_use]
    pub fn max_key_lookups(&self) -> usize {
        self.max_key_lookups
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

    #[must_use]
    pub fn with_max_tokens(mut self, value: usize) -> Self {
        self.max_tokens = value;
        self
    }

    #[must_use]
    pub fn with_max_key_lookups(mut self, value: usize) -> Self {
        self.max_key_lookups = value;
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
