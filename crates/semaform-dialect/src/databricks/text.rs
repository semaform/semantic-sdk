//! Functions of text.

use semaform_expr::Expr;

use super::functions::{null_of, of_arguments, strict};
use super::types::Type;
use super::value::{Value, guarded};
use super::write::{Made, Walk};

/// What the portable `TRIM` removes. Databricks has no escape for the last two characters.
const WHITESPACE: &str = r"' \t\n\r' || CHAR(11) || CHAR(12)";

/// A `CHAR(n)` without the spaces at its end. Databricks ignores them where a column with this
/// type is compared, and not in anything that is made of it, such as a field of a Metric View.
pub(super) fn without_padding(value: &Value) -> Value {
    let sql = format!("TRIM(TRAILING ' ' FROM {})", value.sql);
    guarded(sql, Type::Text, &[value])
}

impl Walk<'_> {
    /// A function of one text.
    pub(super) fn of_text(&mut self, name: &str, value_type: Type, items: &[Expr]) -> Made {
        let values = self.text_arguments(items)?;
        Ok(strict(name, value_type, &values))
    }

    pub(super) fn trim(&mut self, sides: &str, items: &[Expr]) -> Made {
        let values = self.text_arguments(items)?;
        let sql: String = values.iter().map(|it| it.sql.as_str()).collect();
        let sql = format!("TRIM({sides} ({WHITESPACE}) FROM {sql})");
        Ok(of_arguments(sql, Type::Text, &values))
    }

    pub(super) fn side(&mut self, name: &str, text: &Expr, count: &Expr) -> Made {
        let (text, count) = (self.text_argument(text), self.length(count));
        Ok(strict(name, Type::Text, &[text?, count?]))
    }

    pub(super) fn substring(&mut self, text: &Expr, start: &Expr, count: &Expr) -> Made {
        let text = self.text_argument(text);
        let start = self.place(start);
        let count = self.length(count);
        let values = [text?, start?, count?];
        Ok(strict("SUBSTR", Type::Text, &values))
    }

    pub(super) fn replace(&mut self, text: &Expr, searched: &Expr, new: &Expr) -> Made {
        let text = self.text_argument(text);
        let searched = self.literal_text(searched);
        let new = self.text_argument(new);
        let values = [text?, searched?, new?];
        Ok(strict("REPLACE", Type::Text, &values))
    }

    pub(super) fn split_part(&mut self, text: &Expr, delimiter: &Expr, index: &Expr) -> Made {
        let text = self.text_argument(text);
        let delimiter = self.literal_text(delimiter);
        let index = self.place(index);
        let values = [text?, delimiter?, index?];
        Ok(strict("SPLIT_PART", Type::Text, &values))
    }

    /// A count of characters.
    fn length(&mut self, item: &Expr) -> Made {
        let value = self.whole(item)?;
        match value.number_literal() {
            Some((number, true)) if !number.is_zero() => {
                let message = "a count of characters cannot be negative";
                Err(self.no_equivalent(item.into(), message))
            }
            _ => self.int(value, 1, item.into()),
        }
    }

    /// A place, as a literal from 1.
    fn place(&mut self, item: &Expr) -> Made {
        let value = self.whole(item)?;
        match value.number_literal() {
            Some((number, false)) if !number.is_zero() => self.int(value, 1, item.into()),
            _ => {
                let message = "this has to be a literal from 1, because warehouses count \
                               differently from 0 or from the end";
                Err(self.no_equivalent(item.into(), message))
            }
        }
    }

    /// No page says where an empty text is.
    pub(super) fn position(&mut self, needle: &Expr, haystack: &Expr) -> Made {
        let (needle, haystack) = (self.literal_text(needle), self.text_argument(haystack));
        Ok(strict("POSITION", Type::Int, &[needle?, haystack?]))
    }

    /// The pages of these say that null gives null.
    pub(super) fn search(&mut self, name: &str, text: &Expr, searched: &Expr) -> Made {
        let text = self.text_argument(text);
        let searched = self.literal_text(searched);
        let values = [text?, searched?];
        if values.iter().any(|it| it.value_type == Type::Null) {
            return Ok(null_of(Type::Boolean, &values));
        }
        let [text, searched] = &values;
        let sql = format!("{name}({}, {})", text.sql, searched.sql);
        Ok(Value::of(sql, Type::Boolean, &[text, searched]))
    }
}
