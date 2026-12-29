//! A small shop, as the caller of the crate sees it.
#![allow(dead_code, unused_imports, reason = "each test file uses some of this")]

pub mod cases;
pub mod databricks;
pub mod evaluate;
pub mod generate;
pub mod hostile;

use std::collections::HashMap;
use std::sync::Arc;

use semaform_dialect::snowflake::{Column, Source, Type, part};
use semaform_dialect::{Name, databricks as target};
use semaform_expr::{
    CheckedModel, DatasetId, DatasetMetricId, FieldId, Ident, MetricId, Owner, check, parse_text,
    resolve,
};
use semaform_model::{Format, load_str};

/// The name of the field or metric that a test adds.
pub const ADDED: &str = "the_case";

/// Loads, resolves and checks a document. The error is what was found.
pub fn checked(document: &str) -> Result<CheckedModel, String> {
    let model = load_str("shop.yaml", document, Format::Yaml).map_err(|it| it.to_string())?;
    let resolved = resolve(Arc::new(model.model)).map_err(|it| it.to_string())?;
    let checked = check(resolved.model).map_err(|it| it.to_string())?;
    Ok(checked.model)
}

/// The first field or metric with this name.
pub fn owner(model: &CheckedModel, name: &str) -> Owner {
    let resolved = model.resolved();
    let field = resolved
        .fields()
        .find(|it| resolved.field(*it).expect("a field").name().value == name);
    let metric = resolved
        .metrics()
        .find(|it| resolved.metric(*it).expect("a metric").name().value == name);
    field
        .map(Owner::Field)
        .or(metric.map(Owner::Metric))
        .unwrap_or_else(|| panic!("no {name}"))
}

/// What Databricks has for a model. Columns are found without regard to case. A field `x` is
/// named `f_x` and a metric `m_x`, since a field must not have the name of a column.
pub struct Lake<'a> {
    pub model: &'a CheckedModel,
    /// Dataset, name and type.
    pub columns: Vec<(String, String, target::Type)>,
}

impl<'a> Lake<'a> {
    pub fn of_files(model: &'a CheckedModel) -> Self {
        let datasets = ["orders", "customers"].into_iter();
        let columns = datasets.flat_map(|dataset| {
            cases::columns_of(dataset).map(|(name, it)| (dataset.to_owned(), name, it.databricks()))
        });
        Self {
            model,
            columns: columns.collect(),
        }
    }
}

/// A declared name with a prefix.
fn prefixed(prefix: char, declared: &str) -> Option<Name> {
    let expr = parse_text(declared).ok()?;
    let semaform_expr::ExprKind::Name(name) = expr.kind() else {
        return None;
    };
    let part = target::part(name.parts.first()?).ok()?;
    Name::new([format!("{prefix}_{part}")]).ok()
}

impl target::Source for Lake<'_> {
    fn column(&self, dataset: DatasetId, column: &Ident) -> Option<target::Column> {
        let dataset = &self.model.resolved().dataset(dataset)?.name().value;
        let wanted = target::part(column).ok()?.to_lowercase();
        let found = self.columns.iter();
        let mut found = found.filter(|it| it.0 == *dataset && it.1.to_lowercase() == wanted);
        let (_, name, column_type) = found.next()?;
        Some(target::Column {
            name: Name::new([name.as_str()]).ok()?,
            column_type: *column_type,
        })
    }

    fn field(&self, field: FieldId) -> Option<Name> {
        prefixed('f', &self.model.resolved().field(field)?.name().value)
    }

    fn metric(&self, metric: DatasetMetricId) -> Option<Name> {
        let metric = self.model.resolved().metric(MetricId::Dataset(metric))?;
        prefixed('m', &metric.name().value)
    }
}

/// Names everything as it is declared, and knows the columns of a model.
pub struct Shop {
    pub model: CheckedModel,
    /// By dataset and name.
    pub columns: HashMap<(String, String), Type>,
}

fn stored(declared: &str) -> Option<String> {
    let expr = parse_text(declared).ok()?;
    let semaform_expr::ExprKind::Name(name) = expr.kind() else {
        return None;
    };
    part(name.parts.first()?).ok()
}

impl Source for Shop {
    fn column(&self, dataset: DatasetId, column: &Ident) -> Option<Column> {
        let dataset = self.model.resolved().dataset(dataset)?.name();
        let name = part(column).ok()?;
        let column_type = *self.columns.get(&(dataset.value.clone(), name.clone()))?;
        Some(Column {
            name: Name::new([name]).ok()?,
            column_type,
        })
    }

    fn field(&self, field: FieldId) -> Option<Name> {
        let field = self.model.resolved().field(field)?;
        Name::new([stored(&field.name().value)?]).ok()
    }

    fn metric(&self, metric: DatasetMetricId) -> Option<Name> {
        let metric = self.model.resolved().metric(MetricId::Dataset(metric))?;
        Name::new([stored(&metric.name().value)?]).ok()
    }
}
