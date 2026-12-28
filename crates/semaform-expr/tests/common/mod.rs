//! Helpers shared by the tests.
#![allow(dead_code)] // Each test file uses some of them.

pub mod checking;
pub mod documents;
pub mod signatures;
pub mod valid;

use std::time::Duration;

use semaform_expr::*;

/// The tree without ranges. `reference.tsv` uses the same form.
pub fn show(expr: &Expr) -> String {
    format!("{expr:?}")
}

fn show_ident(ident: &Ident) -> String {
    if ident.quoted {
        quote(&ident.value, '"')
    } else {
        ident.value.clone()
    }
}

fn quote(value: &str, mark: char) -> String {
    let doubled = value.replace(mark, &format!("{mark}{mark}"));
    format!("{mark}{doubled}{mark}")
}

pub fn arithmetic(op: ArithmeticOp) -> &'static str {
    match op {
        ArithmeticOp::Add => "+",
        ArithmeticOp::Subtract => "-",
        ArithmeticOp::Concat => "||",
        ArithmeticOp::Multiply => "*",
        ArithmeticOp::Divide => "/",
        ArithmeticOp::Remainder => "%",
        other => panic!("no text for {other:?}"),
    }
}

pub fn comparison(op: ComparisonOp) -> &'static str {
    match op {
        ComparisonOp::Equal => "=",
        ComparisonOp::NotEqual => "<>",
        ComparisonOp::Less => "<",
        ComparisonOp::LessOrEqual => "<=",
        ComparisonOp::Greater => ">",
        ComparisonOp::GreaterOrEqual => ">=",
    }
}

/// The expressions directly in this one, in the order written.
pub fn children(expr: &Expr) -> Vec<&Expr> {
    let mut found = Vec::new();
    match expr.kind() {
        ExprKind::Name(_)
        | ExprKind::Literal(_)
        | ExprKind::TypedLiteral(_)
        | ExprKind::CurrentDatetime(_) => {}
        ExprKind::Sign(it) => found.push(&it.operand),
        ExprKind::Chain(it) => {
            found.push(&it.first);
            found.extend(it.rest.iter().map(|step| &step.operand));
        }
        ExprKind::Not(it) => found.push(&it.operand),
        ExprKind::Logic(it) => found.extend(&it.operands),
        ExprKind::Comparison(it) => found.extend([&it.left, &it.right]),
        ExprKind::Between(it) => found.extend([&it.operand, &it.low, &it.high]),
        ExprKind::InList(it) => {
            found.push(&it.operand);
            found.extend(&it.items);
        }
        ExprKind::Like(it) => found.extend([&it.operand, &it.pattern]),
        ExprKind::IsNull(it) => found.push(&it.operand),
        ExprKind::IsDistinctFrom(it) => found.extend([&it.left, &it.right]),
        ExprKind::Case(it) => {
            found.extend(&it.operand);
            found.extend(
                it.branches
                    .iter()
                    .flat_map(|it| [&it.condition, &it.result]),
            );
            found.extend(&it.otherwise);
        }
        ExprKind::Cast(it) => found.push(&it.operand),
        ExprKind::Extract(it) => found.push(&it.operand),
        ExprKind::Position(it) => found.extend([&it.needle, &it.haystack]),
        ExprKind::Call(it) => {
            match &it.arguments {
                Arguments::Star(_) => {}
                Arguments::Ordinary(items) | Arguments::Distinct { items, .. } => {
                    found.extend(items);
                }
                other => panic!("no children for {other:?}"),
            }
            found.extend(
                it.within_group
                    .iter()
                    .flat_map(|it| &it.items)
                    .map(|it| &it.expr),
            );
            found.extend(it.filter.iter().map(|it| &it.predicate));
            if let Some(window) = &it.over {
                found.extend(window.partition_by.iter().flat_map(|it| &it.items));
                found.extend(
                    window
                        .order_by
                        .iter()
                        .flat_map(|it| &it.items)
                        .map(|it| &it.expr),
                );
                for bound in window
                    .frame
                    .iter()
                    .flat_map(|it| [Some(&it.start), it.end.as_ref()])
                {
                    if let Some(FrameBoundKind::Preceding(it) | FrameBoundKind::Following(it)) =
                        bound.map(|bound| &bound.kind)
                    {
                        found.push(it);
                    }
                }
            }
        }
        other => panic!("no children for {other:?}"),
    }
    found
}

/// Runs `work` with 1 MiB of stack.
pub fn on_a_small_stack(work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(work)
        .expect("a thread")
        .join()
        .expect("no panic");
}

/// Parses, debug-prints, clones and drops the tree of `text`.
pub fn live_through(text: &str) {
    let expr = parse_text(text).unwrap_or_else(|error| panic!("{error}"));
    let shown = show(&expr);
    let copy = expr.clone();
    assert_eq!(format!("{expr:#?}"), shown);
    drop(expr);
    assert_eq!(show(&copy), shown);
}

const AND: u8 = 2;
const NOT: u8 = 3;
const PREDICATE: u8 = 4;
const VALUE: u8 = 5;
const PRODUCT: u8 = 6;
const SIGNED: u8 = 7;
const PRIMARY: u8 = 8;

enum Piece<'a> {
    Text(String),
    /// Goes in parentheses if it is looser than the level.
    Expr(&'a Expr, u8),
}

/// Text with expressions in it that are still to be written, for [`sql`].
#[derive(Default)]
struct Pieces<'a>(Vec<Piece<'a>>);

impl<'a> Pieces<'a> {
    fn text(&mut self, text: impl Into<String>) {
        self.0.push(Piece::Text(text.into()));
    }

    fn expr(&mut self, expr: &'a Expr, level: u8) {
        self.0.push(Piece::Expr(expr, level));
    }

    /// Writes each item after a space.
    fn exprs(&mut self, items: impl IntoIterator<Item = &'a Expr>) {
        for item in items {
            self.text(" ");
            self.expr(item, 0);
        }
    }

    /// Writes items with commas between them.
    fn commas(&mut self, items: impl IntoIterator<Item = &'a Expr>, level: u8) {
        for (at, item) in items.into_iter().enumerate() {
            self.text(if at == 0 { "" } else { ", " });
            self.expr(item, level);
        }
    }
}

/// SQL that gives the same tree, with parentheses only where they may matter.
pub fn sql(expr: &Expr) -> String {
    let mut text = String::new();
    let mut left = vec![Piece::Expr(expr, 0)];
    while let Some(piece) = left.pop() {
        match piece {
            Piece::Text(piece) => text += &piece,
            Piece::Expr(expr, level) => {
                let mut pieces = Pieces::default();
                let looser = level_of(expr) < level;
                pieces.text(if looser { "(" } else { "" });
                sql_expr(expr, &mut pieces);
                pieces.text(if looser { ")" } else { "" });
                left.extend(pieces.0.into_iter().rev());
            }
        }
    }
    text
}

fn level_of(expr: &Expr) -> u8 {
    match expr.kind() {
        ExprKind::Logic(it) => match it.op {
            LogicOp::Or => 1,
            LogicOp::And => AND,
        },
        ExprKind::Not(_) => NOT,
        ExprKind::Comparison(_)
        | ExprKind::Between(_)
        | ExprKind::InList(_)
        | ExprKind::Like(_)
        | ExprKind::IsNull(_)
        | ExprKind::IsDistinctFrom(_) => PREDICATE,
        ExprKind::Chain(it) => match it.rest[0].op {
            ArithmeticOp::Add | ArithmeticOp::Subtract | ArithmeticOp::Concat => VALUE,
            _ => PRODUCT,
        },
        ExprKind::Sign(_) => SIGNED,
        _ => PRIMARY,
    }
}

fn sql_expr<'a>(expr: &'a Expr, out: &mut Pieces<'a>) {
    // An operand at the level of its own operator has to keep its parentheses.
    let inner = level_of(expr) + 1;
    let word = |negated, name: &str| format!(" {}{name} ", if negated { "NOT " } else { "" });
    match expr.kind() {
        ExprKind::Sign(it) => {
            // The space keeps two signs from starting a comment.
            out.text(if it.negative { "- " } else { "+ " });
            out.expr(&it.operand, SIGNED);
        }
        ExprKind::Chain(it) => {
            out.expr(&it.first, inner);
            for step in &it.rest {
                out.text(format!(" {} ", arithmetic(step.op)));
                out.expr(&step.operand, inner);
            }
        }
        ExprKind::Not(it) => {
            out.text("NOT ");
            out.expr(&it.operand, NOT);
        }
        ExprKind::Logic(it) => {
            for (at, operand) in it.operands.iter().enumerate() {
                out.text(match it.op {
                    _ if at == 0 => "",
                    LogicOp::And => " AND ",
                    LogicOp::Or => " OR ",
                });
                out.expr(operand, inner);
            }
        }
        ExprKind::Comparison(it) => {
            out.expr(&it.left, VALUE);
            out.text(format!(" {} ", comparison(it.op)));
            out.expr(&it.right, VALUE);
        }
        ExprKind::Between(it) => {
            out.expr(&it.operand, VALUE);
            out.text(word(it.negated, "BETWEEN"));
            out.expr(&it.low, VALUE);
            out.text(" AND ");
            out.expr(&it.high, VALUE);
        }
        ExprKind::InList(it) => {
            out.expr(&it.operand, VALUE);
            out.text(word(it.negated, "IN") + "(");
            out.commas(&it.items, VALUE);
            out.text(")");
        }
        ExprKind::Like(it) => {
            out.expr(&it.operand, VALUE);
            out.text(word(
                it.negated,
                if it.ignores_case { "ILIKE" } else { "LIKE" },
            ));
            out.expr(&it.pattern, VALUE);
        }
        ExprKind::IsNull(it) => {
            out.expr(&it.operand, VALUE);
            out.text(format!(" IS{}NULL", word(it.negated, "")));
        }
        ExprKind::IsDistinctFrom(it) => {
            out.expr(&it.left, VALUE);
            out.text(format!(" IS{}DISTINCT FROM ", word(it.negated, "")));
            out.expr(&it.right, VALUE);
        }
        ExprKind::TypedLiteral(it) => {
            let name = match it.literal_type {
                LiteralType::Date => "DATE",
                LiteralType::Time => "TIME",
                LiteralType::Timestamp => "TIMESTAMP",
                LiteralType::TimestampNtz => "TIMESTAMP_NTZ",
                other => panic!("no text for {other:?}"),
            };
            out.text(format!("{name} {}", quote(&it.value, '\'')));
        }
        ExprKind::CurrentDatetime(kind) => out.text(match kind {
            DatetimeKind::Date => "CURRENT_DATE",
            DatetimeKind::Time => "CURRENT_TIME",
            DatetimeKind::Timestamp => "CURRENT_TIMESTAMP",
            other => panic!("no text for {other:?}"),
        }),
        ExprKind::Case(it) => {
            out.text("CASE");
            out.exprs(&it.operand);
            for branch in &it.branches {
                out.text(" WHEN");
                out.exprs([&branch.condition]);
                out.text(" THEN");
                out.exprs([&branch.result]);
            }
            if let Some(otherwise) = &it.otherwise {
                out.text(" ELSE");
                out.exprs([otherwise]);
            }
            out.text(" END");
        }
        ExprKind::Cast(it) => {
            out.text(if it.null_on_failure {
                "TRY_CAST("
            } else {
                "CAST("
            });
            out.expr(&it.operand, 0);
            out.text(format!(" AS {}", show_ident(&it.target.name)));
            let numbers: Vec<_> = it.target.arguments.iter().map(|it| &*it.text).collect();
            if !numbers.is_empty() {
                out.text(format!("({})", numbers.join(", ")));
            }
            out.text(")");
        }
        ExprKind::Extract(it) => {
            out.text(format!("EXTRACT({} FROM", show_ident(&it.field)));
            out.exprs([&it.operand]);
            out.text(")");
        }
        ExprKind::Position(it) => {
            // An `IN` in either operand could be taken for the one between them.
            out.text("POSITION(");
            out.expr(&it.needle, VALUE);
            out.text(" IN ");
            out.expr(&it.haystack, VALUE);
            out.text(")");
        }
        ExprKind::Call(it) => sql_call(it, out),
        // Names and simple literals look the same in both forms.
        _ => out.text(show(expr)),
    }
}

fn sql_call<'a>(call: &'a Call, out: &mut Pieces<'a>) {
    out.text(show_ident(&call.name) + "(");
    match &call.arguments {
        Arguments::Star(_) => out.text("*"),
        Arguments::Ordinary(items) => {
            // `POSITION(x IN (a))` is no call, but `POSITION((x IN (a)))` is.
            let is_position = !call.name.quoted && call.name.value.eq_ignore_ascii_case("position");
            out.commas(items, if is_position { VALUE } else { 0 });
        }
        Arguments::Distinct { items, .. } => {
            out.text("DISTINCT ");
            out.commas(items, 0);
        }
        other => panic!("no text for {other:?}"),
    }
    out.text(")");
    if let Some(order) = &call.within_group {
        out.text(" WITHIN GROUP (");
        sql_order(order, out);
        out.text(")");
    }
    if let Some(filter) = &call.filter {
        out.text(" FILTER (WHERE");
        out.exprs([&filter.predicate]);
        out.text(")");
    }
    if let Some(window) = &call.over {
        out.text(" OVER (");
        if let Some(partition) = &window.partition_by {
            out.text("PARTITION BY ");
            out.commas(&partition.items, 0);
        }
        if let Some(order) = &window.order_by {
            out.text(" ");
            sql_order(order, out);
        }
        if let Some(frame) = &window.frame {
            out.text(match frame.unit {
                FrameUnit::Rows => " ROWS ",
                FrameUnit::Range => " RANGE ",
                other => panic!("no text for {other:?}"),
            });
            if let Some(end) = &frame.end {
                out.text("BETWEEN ");
                sql_bound(&frame.start, out);
                out.text(" AND ");
                sql_bound(end, out);
            } else {
                sql_bound(&frame.start, out);
            }
        }
        out.text(")");
    }
}

fn sql_order<'a>(order: &'a OrderBy, out: &mut Pieces<'a>) {
    for (at, item) in order.items.iter().enumerate() {
        out.text(if at == 0 { "ORDER BY " } else { ", " });
        out.expr(&item.expr, 0);
        out.text(match item.direction.as_ref().map(|it| it.value) {
            None => "",
            Some(Direction::Ascending) => " ASC",
            Some(Direction::Descending) => " DESC",
        });
        out.text(match item.nulls.as_ref().map(|it| it.value) {
            None => "",
            Some(NullPlacement::First) => " NULLS FIRST",
            Some(NullPlacement::Last) => " NULLS LAST",
        });
    }
}

fn sql_bound<'a>(bound: &'a FrameBound, out: &mut Pieces<'a>) {
    let (offset, word) = match &bound.kind {
        FrameBoundKind::UnboundedPreceding => return out.text("UNBOUNDED PRECEDING"),
        FrameBoundKind::UnboundedFollowing => return out.text("UNBOUNDED FOLLOWING"),
        FrameBoundKind::CurrentRow => return out.text("CURRENT ROW"),
        FrameBoundKind::Preceding(offset) => (offset, " PRECEDING"),
        FrameBoundKind::Following(offset) => (offset, " FOLLOWING"),
        other => panic!("no text for {other:?}"),
    };
    // A column called `unbounded` is only one in parentheses.
    let is_name = matches!(offset.kind(), ExprKind::Name(_));
    out.expr(offset, if is_name { PRIMARY + 1 } else { 0 });
    out.text(word);
}

/// Checks that `time`, given an input size, grows about as fast as the size: under 24
/// times as long for 8 times the input. Quadratic work takes 64 times as long. Another
/// process can slow down one measurement, so only repeated failures count.
#[track_caller]
pub fn assert_near_linear(largest: usize, time: impl Fn(usize) -> Duration) {
    let mut measured = Vec::new();
    for _ in 0..3 {
        let (small, large) = (time(largest / 8), time(largest));
        if large <= small * 24 {
            return;
        }
        measured.push((small, large));
    }
    panic!("8 times the input took over 24 times as long: {measured:?}");
}
