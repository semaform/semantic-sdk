use std::num::NonZeroUsize;

/// Limits applied while checking a model. Resolving it has already limited its size.
#[derive(Clone, Copy, Debug)]
pub struct CheckLimits {
    max_errors: NonZeroUsize,
    max_warnings: usize,
}

impl Default for CheckLimits {
    /// 1,000 errors and 1,000 warnings.
    fn default() -> Self {
        Self {
            max_errors: const { NonZeroUsize::new(1_000).unwrap() },
            max_warnings: 1_000,
        }
    }
}

impl CheckLimits {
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
