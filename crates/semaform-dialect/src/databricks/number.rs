//! How many digits Databricks' numbers have, and how far they can be from the exact result.
//!
//! The digits of each result are documented by Spark. Past 38 it leaves out digits after the
//! point and rounds. So each operation is planned here: what its operands are cast to, and
//! what a result that was rounded is cast to, so that its type is always the same.

use crate::shared::error::Bound;
pub(crate) use crate::shared::exact::MAX_DIGITS;
use crate::shared::exact::{Digits, KEPT, TooWide};

/// The most digits after the point.
pub(crate) const MAX_SCALE: u8 = 38;

/// `None` if Databricks has no such type.
pub(crate) fn digits_of(before: u8, after: u8) -> Option<Digits> {
    Digits::new(before, after, MAX_SCALE)
}

/// How far a result can be off that Databricks rounds, and that is then cast to `scale` digits
/// after the point. Both can round by half of that.
pub(crate) fn bound_of_rounding(scale: u8) -> Option<Bound> {
    Bound::of_unit(scale)
}

/// What the operands of an operation are cast to, if they have other digits, and the digits of
/// the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) left: Digits,
    pub(crate) right: Digits,
    pub(crate) result: Digits,
    /// Whether Databricks can round the result, so that it has to be cast to those digits.
    pub(crate) is_rounded: bool,
}

impl Plan {
    fn new(left: Digits, right: Digits, before: u8, after: u8) -> Result<Self, TooWide> {
        let result = digits_of(before, after).ok_or(TooWide {
            room: MAX_DIGITS.saturating_sub(after),
        })?;
        Ok(Self {
            left,
            right,
            result,
            is_rounded: false,
        })
    }
}

/// `left + right`, and also `left - right`.
pub(crate) fn sum(left: Digits, right: Digits) -> Result<Plan, TooWide> {
    let after = left.after.max(right.after);
    let room = MAX_DIGITS.saturating_sub(1).saturating_sub(after);
    let (left, right) = (left.within(room)?, right.within(room)?);
    let before = left.before.max(right.before).saturating_add(1);
    Plan::new(left, right, before, after)
}

/// `left * right`. An operand that is a literal is `fixed`, and keeps all of its digits,
/// because casting it to less would always fail.
pub(crate) fn product(left: Digits, right: Digits, fixed: (bool, bool)) -> Result<Plan, TooWide> {
    let exact = left.after.saturating_add(right.after);
    let after = exact.min(left.after.max(right.after).max(KEPT));
    // The result has one digit more than both together.
    let room = MAX_DIGITS.saturating_sub(1).saturating_sub(after);
    let half = room / 2;
    let (for_left, for_right) = if left.before.saturating_add(right.before) <= room {
        (left.before, right.before)
    } else if fixed.0 || (!fixed.1 && left.before <= half) {
        (left.before, room.saturating_sub(left.before))
    } else if fixed.1 || right.before <= half {
        (room.saturating_sub(right.before), right.before)
    } else {
        (half, half)
    };
    let (left, right) = (left.within(for_left)?, right.within(for_right)?);
    let before = left.before.saturating_add(right.before).saturating_add(1);
    match Plan::new(left, right, before, exact) {
        Ok(plan) => Ok(plan),
        Err(_) => Ok(Plan {
            is_rounded: true,
            ..Plan::new(left, right, before, after)?
        }),
    }
}

/// `left / right`.
pub(crate) fn quotient(left: Digits, right: Digits) -> Result<Plan, TooWide> {
    let after = left.after.max(KEPT);
    let room = MAX_DIGITS.saturating_sub(after).saturating_sub(right.after);
    let left = left.within(room)?;
    let left = digits_of(left.before, after).ok_or(TooWide { room })?;
    let before = left.before.saturating_add(right.after);
    Ok(Plan {
        is_rounded: true,
        ..Plan::new(left, right, before, after)?
    })
}

/// `left % right`. Both get one type, about which all pages agree.
pub(crate) fn remainder(left: Digits, right: Digits) -> Result<Plan, TooWide> {
    let after = left.after.max(right.after);
    let room = MAX_DIGITS.saturating_sub(after);
    let before = left.before.max(right.before);
    let both = Digits { before, after }.within(room)?;
    Plan::new(both, both, both.before, both.after)
}

/// One type for all of these. `None` if there are none.
pub(crate) fn common(all: &[Digits]) -> Option<Result<Digits, TooWide>> {
    let after = all.iter().map(|it| it.after).max()?;
    let before = all.iter().map(|it| it.before).max()?;
    let room = MAX_DIGITS.saturating_sub(after);
    Some(Digits { before, after }.within(room))
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;
    use num_rational::BigRational;
    use num_traits::{Signed, Zero};
    use proptest::prelude::*;

    use super::*;
    use crate::shared::exact::testing::{exact, keep, number, operand_to, ten_to};

    type Pair = (u8, u8);

    /// Operands and result as precision and scale, and whether the result is cast.
    #[track_caller]
    fn check(plan: Result<Plan, TooWide>, expected: Result<(Pair, Pair, Pair, bool), u8>) {
        let show = |it: Digits| (it.precision(), it.after);
        let found = plan.map(|it| {
            let result = show(it.result);
            (show(it.left), show(it.right), result, it.is_rounded)
        });
        assert_eq!(found.map_err(|it| it.room), expected);
    }

    #[test]
    fn operands_get_room_for_the_result() {
        let of = |it: Pair| number(it.0, it.1);
        let all = |plan: fn(Digits, Digits) -> Result<Plan, TooWide>, a, b| plan(of(a), of(b));
        let times = |l, r| product(l, r, (false, false));
        check(
            all(sum, (12, 2), (12, 2)),
            Ok(((12, 2), (12, 2), (13, 2), false)),
        );
        check(
            all(sum, (38, 2), (38, 2)),
            Ok(((37, 2), (37, 2), (38, 2), false)),
        );
        check(
            all(times, (18, 9), (18, 9)),
            Ok(((18, 9), (18, 9), (37, 18), false)),
        );
        check(all(times, (38, 4), (38, 4)), Err(14));
        check(
            all(times, (38, 2), (12, 2)),
            Ok(((25, 2), (12, 2), (38, 4), false)),
        );
        check(
            all(times, (20, 10), (20, 10)),
            Ok(((20, 10), (20, 10), (33, 12), true)),
        );
        check(
            all(quotient, (12, 2), (38, 0)),
            Ok(((22, 12), (38, 0), (22, 12), true)),
        );
        check(
            all(quotient, (38, 2), (38, 2)),
            Ok(((36, 12), (38, 2), (38, 12), true)),
        );
        check(
            all(remainder, (12, 2), (5, 3)),
            Ok(((13, 3), (13, 3), (13, 3), false)),
        );
        check(all(remainder, (38, 0), (38, 30)), Err(8));
    }

    /// The precision and scale that Spark gives a result, and whether that is an error and not
    /// a rounded number if there is no room.
    fn spark(name: &str, l: Digits, r: Digits, allows_loss: bool) -> (u32, u32) {
        let [l1, s1, l2, s2] = [l.before, l.after, r.before, r.after].map(u32::from);
        let p2 = l2 + s2;
        let (before, after) = match name {
            "sum" => (l1.max(l2) + 1, s1.max(s2)),
            "product" => (l1 + l2 + 1, s1 + s2),
            "quotient" => (l1 + s2, (s1 + p2 + 1).max(6)),
            _ => (l1.min(l2), s1.max(s2)),
        };
        if before + after <= 38 {
            return (before + after, after);
        }
        if allows_loss {
            return (38, after.min(6).max(38_u32.saturating_sub(before)));
        }
        if name == "quotient" {
            let (before, after) = (before.min(38), after.min(38));
            let over = (before + after).saturating_sub(38);
            return (
                38,
                if over > 0 {
                    after - over / 2 - 1
                } else {
                    after
                },
            );
        }
        (38, after.min(38))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20_000))]

        #[test]
        fn plans_stay_within_their_bound((l, a) in operand_to(38), (r, b) in operand_to(38)) {
            let (a, b) = (exact(&a, l.after), exact(&b, r.after));
            for (name, plan) in [
                ("sum", sum(l, r)),
                ("product", product(l, r, (false, false))),
                ("quotient", quotient(l, r)),
                ("remainder", remainder(l, r)),
            ] {
                let Ok(plan) = plan else { continue };
                for (cast, given) in [(plan.left, l), (plan.right, r)] {
                    prop_assert!(cast.after >= given.after);
                    prop_assert!(cast.before >= given.before.min(15), "{name} {plan:?}");
                }
                let holds = |it: Digits, value: &BigRational| {
                    value.abs() < BigRational::from(ten_to(it.before))
                };
                if !holds(plan.left, &a) || !holds(plan.right, &b) {
                    continue;
                }
                let value = match name {
                    "sum" => &a + &b,
                    "product" => &a * &b,
                    _ if b.is_zero() => continue,
                    "quotient" => &a / &b,
                    _ => &a - &b * (&a / &b).trunc(),
                };
                let limit = if plan.is_rounded {
                    let bound = bound_of_rounding(plan.result.after);
                    let Some(bound) = bound else { continue };
                    exact(&BigInt::from(bound.0), Bound::SCALE)
                } else {
                    BigRational::zero()
                };
                for allows_loss in [true, false] {
                    let (precision, scale) = spark(name, plan.left, plan.right, allows_loss);
                    if !plan.is_rounded {
                        let result = (plan.result.precision().into(), plan.result.after.into());
                        prop_assert_eq!((precision, scale), result, "{}", name);
                    } else if allows_loss {
                        prop_assert!(scale >= plan.result.after.into(), "{name} {plan:?}");
                    }
                    let scale = u8::try_from(scale).expect("at most 38");
                    let kept = keep(&value, scale, true);
                    let room = u8::try_from(precision).expect("at most 38") - scale;
                    if kept.abs() >= BigRational::from(ten_to(room)) {
                        // An error in ANSI mode, which must not come from the plan.
                        prop_assert!(!allows_loss, "{name} {plan:?}");
                        continue;
                    }
                    let made = keep(&kept, plan.result.after, true);
                    prop_assert!((&made - &value).abs() <= limit, "{name} {value} {made}");
                    prop_assert!(holds(plan.result, &made), "{name} {plan:?}");
                }
            }
        }
    }
}
