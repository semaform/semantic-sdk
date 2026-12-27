//! Loads Apache Ossie semantic models.

#[allow(dead_code)] // removed in Task 8
mod decode;
#[allow(dead_code)] // removed in Task 8
mod diagnostic;
#[allow(dead_code)] // removed in Task 8
mod limits;
#[allow(dead_code)] // removed in Task 8
mod loader;
#[allow(dead_code)] // removed in Task 8
mod model;
#[allow(dead_code)] // removed in Task 8
mod reader;
#[allow(dead_code)] // removed in Task 8
mod span;
#[allow(dead_code)] // removed in Task 8
mod validate;

/// The one document version this crate reads.
pub const SUPPORTED_VERSION: &str = "0.3.0.dev0";

/// The Apache Ossie commit this crate follows. The version alone does not name a
/// revision, because the specification changes under the same version.
pub const SPEC_COMMIT: &str = "f04ba81e3ba6ada74d7f19208af8709bedb10252";
