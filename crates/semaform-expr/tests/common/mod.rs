//! Helpers shared by the tests.
#![allow(dead_code)] // Each test file uses some of them.

use semaform_expr::*;

/// Text with expressions in it that are still to be written.
///
/// Printing works through a list, so that it needs little stack for a deep tree.
#[derive(Default)]
struct Pieces<'a>(Vec<Piece<'a>>);

enum Piece<'a> {
    Text(String),
    Expr(&'a Expr),
}

impl<'a> Pieces<'a> {
    fn text(&mut self, text: impl Into<String>) {
        self.0.push(Piece::Text(text.into()));
    }

    /// Writes each item after a space.
    fn exprs(&mut self, items: impl IntoIterator<Item = &'a Expr>) {
        for item in items {
            self.text(" ");
            self.0.push(Piece::Expr(item));
        }
    }

    fn list(&mut self, name: &str, items: impl IntoIterator<Item = &'a Expr>) {
        self.text(format!("({name}"));
        self.exprs(items);
        self.text(")");
    }
}

/// The tree without ranges. `reference.tsv` uses the same form.
pub fn show(expr: &Expr) -> String {
    let mut text = String::new();
    let mut left = vec![Piece::Expr(expr)];
    while let Some(piece) = left.pop() {
        match piece {
            Piece::Text(piece) => text += &piece,
            Piece::Expr(expr) => {
                let mut pieces = Pieces::default();
                show_expr(expr, &mut pieces);
                left.extend(pieces.0.into_iter().rev());
            }
        }
    }
    text
}

fn show_expr<'a>(expr: &'a Expr, out: &mut Pieces<'a>) {
    match expr.kind() {
        ExprKind::Name(name) => {
            let parts: Vec<_> = name.parts.iter().map(show_ident).collect();
            out.text(parts.join("."));
        }
        ExprKind::Literal(literal) => out.text(match literal {
            Literal::Number(text) => text.clone(),
            Literal::String(value) => quote(value, '\''),
            Literal::Boolean(true) => "TRUE".to_owned(),
            Literal::Boolean(false) => "FALSE".to_owned(),
            Literal::Null => "NULL".to_owned(),
        }),
        ExprKind::TypedLiteral(typed) => {
            let name = match typed.literal_type {
                LiteralType::Date => "date",
                LiteralType::Time => "time",
                LiteralType::Timestamp => "timestamp",
                LiteralType::TimestampNtz => "timestamp_ntz",
            };
            out.text(format!("({name} {})", quote(&typed.value, '\'')));
        }
        ExprKind::CurrentDatetime(kind) => out.text(match kind {
            DatetimeKind::Date => "(current_date)",
            DatetimeKind::Time => "(current_time)",
            DatetimeKind::Timestamp => "(current_timestamp)",
        }),
        ExprKind::Sign(sign) => {
            let name = if sign.negative { "minus" } else { "plus" };
            out.list(name, [&sign.operand]);
        }
        ExprKind::Chain(chain) => {
            out.text("(chain");
            out.exprs([&chain.first]);
            for step in &chain.rest {
                out.text(" ");
                out.list(arithmetic(step.op), [&step.operand]);
            }
            out.text(")");
        }
        ExprKind::Not(not) => out.list("not", [&not.operand]),
        ExprKind::Logic(logic) => match logic.op {
            LogicOp::And => out.list("and", &logic.operands),
            LogicOp::Or => out.list("or", &logic.operands),
        },
        ExprKind::Comparison(it) => out.list(comparison(it.op), [&it.left, &it.right]),
        ExprKind::Between(it) => {
            out.list(
                &not(it.negated, "between"),
                [&it.operand, &it.low, &it.high],
            );
        }
        ExprKind::InList(it) => {
            let items = std::iter::once(&it.operand).chain(&it.items);
            out.list(&not(it.negated, "in"), items);
        }
        ExprKind::Like(it) => {
            let name = if it.ignores_case { "ilike" } else { "like" };
            out.list(&not(it.negated, name), [&it.operand, &it.pattern]);
        }
        ExprKind::IsNull(it) => out.list(&not(it.negated, "null"), [&it.operand]),
        ExprKind::IsDistinctFrom(it) => {
            out.list(&not(it.negated, "distinct"), [&it.left, &it.right]);
        }
        ExprKind::Case(case) => {
            out.text("(case");
            if let Some(operand) = &case.operand {
                out.text(" ");
                out.list("of", [operand]);
            }
            for branch in &case.branches {
                out.text(" ");
                out.list("when", [&branch.condition, &branch.result]);
            }
            if let Some(otherwise) = &case.otherwise {
                out.text(" ");
                out.list("else", [otherwise]);
            }
            out.text(")");
        }
        ExprKind::Cast(cast) => {
            out.text(if cast.null_on_failure {
                "(try_cast"
            } else {
                "(cast"
            });
            out.exprs([&cast.operand]);
            out.text(format!(" (type {}", show_ident(&cast.target.name)));
            for argument in &cast.target.arguments {
                out.text(format!(" {}", argument.text));
            }
            out.text("))");
        }
        ExprKind::Extract(it) => {
            out.list(&format!("extract {}", show_ident(&it.field)), [&it.operand]);
        }
        ExprKind::Position(it) => out.list("position", [&it.needle, &it.haystack]),
        ExprKind::Call(call) => show_call(call, out),
        other => panic!("no form for {other:?}"),
    }
}

fn show_call<'a>(call: &'a Call, out: &mut Pieces<'a>) {
    out.text(format!("(call {}", show_ident(&call.name)));
    match &call.arguments {
        Arguments::Star(_) => out.text(" *"),
        Arguments::Ordinary(items) => out.exprs(items),
        Arguments::Distinct { items, .. } => {
            out.text(" DISTINCT");
            out.exprs(items);
        }
    }
    if let Some(order) = &call.within_group {
        out.text(" (within_group");
        show_sort(order, out);
        out.text(")");
    }
    if let Some(filter) = &call.filter {
        out.text(" ");
        out.list("filter", [&filter.predicate]);
    }
    if let Some(window) = &call.over {
        out.text(" (over");
        if let Some(partition) = &window.partition_by {
            out.text(" ");
            out.list("partition_by", &partition.items);
        }
        if let Some(order) = &window.order_by {
            out.text(" (order_by");
            show_sort(order, out);
            out.text(")");
        }
        if let Some(frame) = &window.frame {
            out.text(match frame.unit {
                FrameUnit::Rows => " (rows",
                FrameUnit::Range => " (range",
            });
            for bound in std::iter::once(&frame.start).chain(&frame.end) {
                out.text(" ");
                show_bound(bound, out);
            }
            out.text(")");
        }
        out.text(")");
    }
    out.text(")");
}

fn show_sort<'a>(order: &'a OrderBy, out: &mut Pieces<'a>) {
    for item in &order.items {
        out.text(" (sort");
        out.exprs([&item.expr]);
        out.text(match item.direction {
            None => "",
            Some(Direction::Ascending) => " asc",
            Some(Direction::Descending) => " desc",
        });
        out.text(match item.nulls {
            None => ")",
            Some(NullPlacement::First) => " nulls_first)",
            Some(NullPlacement::Last) => " nulls_last)",
        });
    }
}

fn show_bound<'a>(bound: &'a FrameBound, out: &mut Pieces<'a>) {
    match &bound.kind {
        FrameBoundKind::UnboundedPreceding => out.text("(unbounded_preceding)"),
        FrameBoundKind::UnboundedFollowing => out.text("(unbounded_following)"),
        FrameBoundKind::CurrentRow => out.text("(current_row)"),
        FrameBoundKind::Preceding(offset) => out.list("preceding", [offset]),
        FrameBoundKind::Following(offset) => out.list("following", [offset]),
    }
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

fn not(negated: bool, name: &str) -> String {
    format!("{}{name}", if negated { "not_" } else { "" })
}

pub fn arithmetic(op: ArithmeticOp) -> &'static str {
    match op {
        ArithmeticOp::Add => "+",
        ArithmeticOp::Subtract => "-",
        ArithmeticOp::Concat => "||",
        ArithmeticOp::Multiply => "*",
        ArithmeticOp::Divide => "/",
        ArithmeticOp::Remainder => "%",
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

/// Runs `work` with 1 MiB of stack.
pub fn on_a_small_stack(work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(work)
        .expect("a thread")
        .join()
        .expect("no panic");
}

/// Parses, walks, clones, debug-prints and drops the tree of `text`.
pub fn live_through(text: &str) {
    let expr = parse_text(text).unwrap_or_else(|error| panic!("{error}"));
    let shown = show(&expr);
    let copy = expr.clone();
    assert!(format!("{expr:?}").len() > shown.len());
    assert!(format!("{expr:#?}").len() > shown.len());
    drop(expr);
    assert_eq!(show(&copy), shown);
}
