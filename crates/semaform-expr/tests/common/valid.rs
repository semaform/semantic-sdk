//! Writes random expressions that make sense, from the functions in `signatures.tsv`.

use super::signatures::{Parameter, Row, rows};

/// The families that an expression can be asked for.
pub const FAMILIES: [&str; 5] = ["number", "string", "boolean", "date", "time"];

/// Makes each choice from random numbers, so that `proptest` can make them smaller. Without
/// any left it takes the first option, which is always a leaf.
pub struct Writer {
    choices: Vec<u16>,
    next: usize,
    rows: Vec<Row>,
    /// Columns or fields by family. An unknown one can be of any.
    pub names: Vec<(&'static str, &'static str)>,
}

impl Writer {
    pub fn new(choices: Vec<u16>, names: Vec<(&'static str, &'static str)>) -> Self {
        Self {
            choices,
            next: 0,
            rows: rows(),
            names,
        }
    }

    pub fn choose(&mut self, count: usize) -> usize {
        let choice = self.choices.get(self.next).copied().unwrap_or(0);
        self.next += 1;
        usize::from(choice) % count
    }

    fn pick<'a>(&mut self, options: &[&'a str]) -> &'a str {
        options[self.choose(options.len())]
    }

    pub fn any(&mut self, depth: usize) -> String {
        let family = FAMILIES[self.choose(FAMILIES.len())];
        self.scalar(family, depth)
    }

    fn leaf(&mut self, family: &str) -> String {
        let literal = match family {
            "number" => self.pick(&["1", "0", "2.5", "3e0", "- 7", "NULL"]),
            "string" => self.pick(&["'a'", "'2026-01-01'", "''", "NULL"]),
            "boolean" => self.pick(&["TRUE", "FALSE", "NULL"]),
            "date" => self.pick(&[
                "DATE '2026-01-01'",
                "CURRENT_TIMESTAMP",
                "TIMESTAMP_NTZ '2026-01-01 10:00:00'",
                "NULL",
            ]),
            "time" => self.pick(&["TIME '10:00:00'", "CURRENT_TIME", "NULL"]),
            other => panic!("no literal for {other}"),
        };
        let names: Vec<_> = self.names.iter().filter(|it| it.0 == family).collect();
        let names: Vec<_> = names.into_iter().map(|it| it.1).collect();
        if names.is_empty() || self.choose(2) == 0 {
            literal.to_owned()
        } else {
            self.pick(&names).to_owned()
        }
    }

    /// An expression of the family. Everything that is not a leaf is in parentheses.
    pub fn scalar(&mut self, family: &str, depth: usize) -> String {
        if depth == 0 {
            return self.leaf(family);
        }
        let inner = depth - 1;
        let mut of = |family: &str| self.scalar(family, inner);
        // Drawn first, so that the operands are drawn in the order written.
        let (a, b) = (of(family), of(family));
        let sql = match (self.choose(6), family) {
            (0, _) => return self.leaf(family),
            (1, _) => {
                let condition = self.scalar("boolean", inner);
                let end = self.pick(&["END", "ELSE NULL END"]);
                match self.choose(3) {
                    0 => format!("CASE WHEN {condition} THEN {a} ELSE {b} END"),
                    1 => format!("CASE WHEN {condition} THEN {a} WHEN {b} IS NULL THEN {b} {end}"),
                    _ => format!("CASE {a} WHEN {b} THEN {b} {end}"),
                }
            }
            (2, _) => {
                let target = match family {
                    "number" => self.pick(&["INTEGER", "DECIMAL(10, 2)", "DOUBLE"]),
                    "string" => "VARCHAR",
                    "boolean" => "BOOLEAN",
                    "date" => self.pick(&["DATE", "TIMESTAMP", "TIMESTAMP_NTZ"]),
                    _ => "TIME",
                };
                let operand = self.any(inner);
                let cast = self.pick(&["CAST", "TRY_CAST"]);
                return format!("{cast}({operand} AS {target})");
            }
            (3, "number") => {
                let c = self.scalar("number", inner);
                let first = self.pick(&["+", "-", "*", "/", "%"]);
                let second = self.pick(&["+", "-", "*", "/", "%"]);
                format!("{a} {first} {b} {second} {c}")
            }
            (3, "string") => format!("{a} || {b}"),
            (3, "boolean") => self.condition(&a, &b, inner),
            _ => return self.call(family, inner),
        };
        format!("({sql})")
    }

    fn condition(&mut self, a: &str, b: &str, inner: usize) -> String {
        let family = FAMILIES[self.choose(FAMILIES.len())];
        let (x, y) = (self.scalar(family, inner), self.scalar(family, inner));
        match self.choose(8) {
            0 => format!("{a} AND {b}"),
            1 => format!("{a} OR {b} OR {a}"),
            2 => format!("NOT {a}"),
            3 => format!("{x} {} {y}", self.pick(&["=", "<>", "<", ">="])),
            4 => format!("{x} BETWEEN {y} AND {x}"),
            5 => format!("{x} NOT IN ({y}, {x})"),
            6 => format!("{x} IS {}", self.pick(&["NULL", "NOT NULL"])),
            _ => format!("{x} IS DISTINCT FROM {y}"),
        }
    }

    /// A metric that computes numbers from `self.names`, which are values of single rows.
    pub fn metric(&mut self, depth: usize) -> String {
        let (a, b) = (self.aggregated(depth), self.aggregated(depth));
        let operator = self.pick(&["+", "-", "*", "/"]);
        match self.choose(5) {
            0 => a,
            1 => format!("{a} {operator} {b}"),
            2 => format!("CASE WHEN {a} > {b} THEN {a} ELSE NULL END"),
            3 => format!("COALESCE({a}, {b}, 0)"),
            _ => self.window(&a, &b),
        }
    }

    /// A window call over values that are aggregates already.
    fn window(&mut self, a: &str, b: &str) -> String {
        let frame = self.pick(&["", " ROWS 2 PRECEDING", " RANGE UNBOUNDED PRECEDING"]);
        // Only the first two take a frame.
        let (call, frame) = match self.choose(5) {
            0 => (format!("SUM({a})"), frame),
            1 => (format!("LAST_VALUE({a})"), frame),
            2 => ("RANK()".to_owned(), ""),
            3 => (format!("LAG({a}, 1, {b})"), ""),
            _ => ("NTILE(4)".to_owned(), ""),
        };
        let family = FAMILIES[self.choose(FAMILIES.len())];
        let partition = self.scalar(family, 1);
        format!("{call} OVER (PARTITION BY {partition} ORDER BY {b}{frame})")
    }

    /// A call of an aggregate that gives a number.
    fn aggregated(&mut self, depth: usize) -> String {
        let is_number = |row: &&Row| row.is_aggregate() && row.name != "AGG";
        let options: Vec<Row> = self.rows.iter().filter(is_number).cloned().collect();
        let mut row = options[self.choose(options.len())].clone();
        // The result of some has the type of the argument.
        for parameter in row.parameters.iter_mut().filter(|it| it.need == "any") {
            parameter.need = "number";
        }
        let mut arguments = self.arguments(&row, "number", depth);
        if arguments.is_empty() && !row.parameters.is_empty() {
            arguments = self.scalar("number", depth);
        }
        let distinct = if row.takes("distinct") {
            self.pick(&["", "DISTINCT "])
        } else {
            ""
        };
        let within = if row.sort_item.is_some() {
            format!(" WITHIN GROUP (ORDER BY {})", self.scalar("number", depth))
        } else {
            String::new()
        };
        let filter = if self.choose(3) == 2 {
            format!(" FILTER (WHERE {})", self.scalar("boolean", depth))
        } else {
            String::new()
        };
        format!("{}({distinct}{arguments}){within}{filter}", row.name)
    }

    /// A call of a scalar function that gives the family.
    fn call(&mut self, family: &str, inner: usize) -> String {
        let can_give = |row: &&Row| {
            row.is_scalar()
                && match row.result {
                    "Integer" | "Numeric" | "remainder" | "hold+Integer" => family == "number",
                    "String" => family == "string",
                    "Boolean" => family == "boolean",
                    "Date" | "Timestamp" | "moved#2" | "moved#3" => family == "date",
                    "hold" => true,
                    "#1" => row.parameters[0].need == "like" || family == "number",
                    other => panic!("a result {other}"),
                }
        };
        let options: Vec<Row> = self.rows.iter().filter(can_give).cloned().collect();
        let Some(row) = (!options.is_empty()).then(|| options[self.choose(options.len())].clone())
        else {
            return self.leaf(family);
        };
        let arguments = self.arguments(&row, family, inner);
        format!("{}({arguments})", row.name)
    }

    pub fn arguments(&mut self, row: &Row, family: &str, inner: usize) -> String {
        let mut arguments = Vec::new();
        for parameter in &row.parameters {
            if (parameter.is_optional || parameter.is_repeated) && self.choose(2) == 0 {
                break;
            }
            arguments.push(self.argument(parameter, family, inner));
        }
        arguments.join(", ")
    }

    pub fn argument(&mut self, parameter: &Parameter, family: &str, inner: usize) -> String {
        if let Some(rule) = parameter.rule {
            return match rule {
                "fraction" => self.pick(&["0.5", "0", "1"]),
                "whole" => self.pick(&["1", "- 2", "0"]),
                "whole>=0" => self.pick(&["1", "0"]),
                "whole>0" => self.pick(&["1", "4"]),
                other => panic!("a rule {other}"),
            }
            .to_owned();
        }
        match parameter.need {
            "any" => self.any(inner),
            "same" | "like" => self.scalar(family, inner),
            "date/part" | "datetime" => self.scalar("date", inner),
            "text" => self.any(inner),
            "unit" => self.pick(&["day", "MONTH", "hour"]).to_owned(),
            "part/EXTRACT" => self.pick(&["'year'", "'DAYOFWEEK'"]).to_owned(),
            "part/DATE_TRUNC" => self.pick(&["'year'", "'hour'"]).to_owned(),
            need => self.scalar(need, inner),
        }
    }
}
