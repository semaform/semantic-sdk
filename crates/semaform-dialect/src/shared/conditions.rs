//! Conditions, and choices between values.

use semaform_expr::{
    Between, Case, Comparison, ComparisonOp, Expr, InList, IsDistinctFrom, IsNull, Logic, LogicOp,
    Not,
};

use super::dialect::{Dialect, Kind, Use};
use super::value::Value;
use super::walk::{Made, Operand, Stop, Walk};

impl<D: Dialect> Walk<'_, D> {
    /// Writes a part that has to be true or false.
    pub(crate) fn condition(&mut self, part: &Expr) -> Made<Value<D>> {
        let value = self.value(part)?;
        let found = value.value_type;
        if found != D::Type::BOOLEAN && found != D::Type::NULL {
            return Err(self.wrong_type(part.into(), found, "a condition"));
        }
        self.exact(&value, part.into())?;
        Ok(value)
    }

    pub(super) fn not(&mut self, it: &Not) -> Made<Value<D>> {
        let operand = self.condition(&it.operand)?;
        let sql = format!("NOT {}", operand.operand());
        Ok(Value::condition(sql, &[&operand]))
    }

    pub(super) fn logic(&mut self, logic: &Logic) -> Made<Value<D>> {
        let operands: Vec<_> = logic.operands.iter().map(|it| self.condition(it)).collect();
        let operands: Vec<_> = operands.into_iter().collect::<Made<_>>()?;
        let op = match logic.op {
            LogicOp::And => " AND ",
            LogicOp::Or => " OR ",
        };
        let sql: Vec<_> = operands.iter().map(Value::operand).collect();
        let operands: Vec<_> = operands.iter().collect();
        Ok(Value::condition(sql.join(op), &operands))
    }

    /// Operands that are compared, with one type.
    pub(crate) fn compared<const N: usize>(&mut self, parts: [&Expr; N]) -> Made<Vec<Value<D>>> {
        let operands = self.values(parts)?;
        self.comparable(operands)
    }

    /// Gives operands that are compared one type.
    pub(crate) fn comparable(&mut self, operands: Vec<Operand<'_, D>>) -> Made<Vec<Value<D>>> {
        let checked: Vec<_> = operands.iter().map(|it| self.exact(&it.0, it.1)).collect();
        checked.into_iter().collect::<Made<()>>()?;
        Ok(D::one_type(self, operands, Use::Compared)?.0)
    }

    pub(super) fn comparison(&mut self, it: &Comparison) -> Made<Value<D>> {
        let operands = self.compared([&it.left, &it.right])?;
        let op = match it.op {
            ComparisonOp::Equal => " = ",
            ComparisonOp::NotEqual => " <> ",
            ComparisonOp::Less => " < ",
            ComparisonOp::LessOrEqual => " <= ",
            ComparisonOp::Greater => " > ",
            ComparisonOp::GreaterOrEqual => " >= ",
        };
        Ok(joined(&operands, op))
    }

    pub(super) fn is_distinct(&mut self, it: &IsDistinctFrom) -> Made<Value<D>> {
        let operands = self.compared([&it.left, &it.right])?;
        let op = if it.negated {
            " IS NOT DISTINCT FROM "
        } else {
            " IS DISTINCT FROM "
        };
        Ok(Value {
            is_never_null: true,
            ..joined(&operands, op)
        })
    }

    pub(super) fn between(&mut self, it: &Between) -> Made<Value<D>> {
        let operands = self.compared([&it.operand, &it.low, &it.high])?;
        let sql: Vec<_> = operands.iter().map(Value::operand).collect();
        let [operand, low, high] = &sql[..] else {
            return Err(Stop);
        };
        let not = if it.negated { "NOT " } else { "" };
        let sql = format!("{operand} {not}BETWEEN {low} AND {high}");
        Ok(Value::condition(sql, &operands.iter().collect::<Vec<_>>()))
    }

    pub(super) fn in_list(&mut self, it: &InList) -> Made<Value<D>> {
        let operands = self.values(std::iter::once(&it.operand).chain(&it.items))?;
        let operands = self.comparable(operands)?;
        let Some((operand, items)) = operands.split_first() else {
            return Err(Stop);
        };
        let items: Vec<_> = items.iter().map(|it| it.sql.as_str()).collect();
        let not = if it.negated { "NOT " } else { "" };
        let sql = format!("{} {not}IN ({})", operand.operand(), items.join(", "));
        Ok(Value::condition(sql, &operands.iter().collect::<Vec<_>>()))
    }

    pub(super) fn is_null(&mut self, it: &IsNull) -> Made<Value<D>> {
        let operand = self.value(&it.operand)?;
        let not = if it.negated { "NOT " } else { "" };
        let sql = format!("{} IS {not}NULL", operand.operand());
        Ok(Value {
            is_never_null: true,
            ..Value::condition(sql, &[&operand])
        })
    }

    pub(super) fn case(&mut self, case: &Case) -> Made<Value<D>> {
        let tests = case.branches.iter().map(|it| &it.condition);
        let tests = if let Some(operand) = &case.operand {
            let operands = self.values(std::iter::once(operand).chain(tests));
            operands.and_then(|it| self.comparable(it))
        } else {
            let tests: Vec<_> = tests.map(|it| self.condition(it)).collect();
            tests.into_iter().collect()
        };
        let results = case.branches.iter().map(|it| &it.result);
        let results = self.values(results.chain(&case.otherwise));
        let (tests, results) = (tests?, results?);
        let (results, value_type) = D::one_type(self, results, Use::Result)?;

        let mut sql = "CASE".to_owned();
        let mut whens = tests.iter();
        if case.operand.is_some()
            && let Some(operand) = whens.next()
        {
            sql.push(' ');
            sql.push_str(&operand.operand());
        }
        let mut thens = results.iter();
        for (when, then) in whens.zip(thens.by_ref()) {
            sql.push_str(&format!(" WHEN {} THEN {}", when.sql, then.sql));
        }
        if let Some(otherwise) = thens.next() {
            sql.push_str(&format!(" ELSE {}", otherwise.sql));
        }
        sql.push_str(" END");
        let made = Value::of(sql, value_type, &results.iter().collect::<Vec<_>>());
        Ok(Value {
            // Which type the branches give together is not relied on.
            is_type_certain: false,
            is_never_null: made.is_never_null && case.otherwise.is_some(),
            ..made.chosen_by(&tests)
        })
    }
}

/// A condition with an operator between its operands.
pub(crate) fn joined<D: Dialect>(operands: &[Value<D>], op: &str) -> Value<D> {
    let sql: Vec<_> = operands.iter().map(Value::operand).collect();
    Value::condition(sql.join(op), &operands.iter().collect::<Vec<_>>())
}
