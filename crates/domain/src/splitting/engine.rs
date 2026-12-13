//! The split engine: given a salary and the user's rules, how much goes where.
//!
//! The rules it follows:
//! - Only active rules count, in priority order: 1 first, 10 last. Of two with the same
//!   priority, the one created first goes first.
//! - A percentage is of the whole salary (`base`), not of what earlier rules left.
//! - Each rule must fit in what's still available when its turn comes. One that doesn't
//!   fit in full is skipped, never partly paid, and later rules still get their turn.
//! - Shares round down to the kobo, so rounding can never take more than there is.
//! - Whatever is left stays in the salary account.
//!
//! It only plans. Moving the money is someone else's job.

use super::{Allocation, Destination, Priority, RuleId, RuleStatus};
use crate::shared::money::{Money, MoneyError};

/// A rule, as the engine needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitRule {
    pub id: RuleId,
    pub destination: Destination,
    pub allocation: Allocation,
    pub priority: Priority,
    pub status: RuleStatus,
}

/// What happened to one rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Send this much.
    Allocated(Money),
    /// It didn't fit in full, so nothing is sent.
    InsufficientFunds { requested: Money, available: Money },
    /// Its share of this salary rounds down to nothing.
    TooSmall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub rule: RuleId,
    pub destination: Destination,
    pub outcome: Outcome,
}

/// The whole split: one step per active rule, in the order they ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Left in the salary account.
    pub remainder: Money,
}

/// Plan a split of `available`, with percentages taken of `base`.
///
/// For a new salary both are its amount. For "Run now" both are what's still in the
/// salary account.
///
/// `rules` are in the order they were created; that settles ties in priority.
pub fn plan(base: Money, mut available: Money, rules: &[SplitRule]) -> Result<Plan, MoneyError> {
    let mut active_rules = rules
        .iter()
        .filter(|rule| rule.status.eq(&RuleStatus::Active))
        .collect::<Vec<&SplitRule>>();

    active_rules.sort_by_key(|rule| rule.priority);

    let steps = active_rules
        .into_iter()
        .map(|rule| match rule.allocation {
            Allocation::Fixed(amt) => {
                let step = match_kobo(amt.money(), &mut available, *rule)?;

                Ok(step)
            }
            Allocation::Percentage(percent) => {
                let basis_point = percent.basis_points();

                let share_amt = base.percent(basis_point)?;

                let step = match_kobo(share_amt, &mut available, *rule)?;

                Ok(step)
            }
        })
        .collect::<Result<Vec<Step>, _>>()?;

    let plan = Plan {
        remainder: available,
        steps,
    };

    Ok(plan)
}

fn match_kobo(
    share_amt: Money,
    available: &mut Money,
    rule: SplitRule,
) -> Result<Step, MoneyError> {
    match share_amt.kobo() {
        0 => Ok(Step {
            rule: rule.id,
            destination: rule.destination,
            outcome: Outcome::TooSmall,
        }),
        amt if amt > available.kobo() => Ok(Step {
            rule: rule.id,
            destination: rule.destination,
            outcome: Outcome::InsufficientFunds {
                requested: share_amt,
                available: *available,
            },
        }),
        _ => {
            let balance = available.checked_sub(share_amt)?;
            *available = balance;
            Ok(Step {
                rule: rule.id,
                destination: rule.destination,
                outcome: Outcome::Allocated(share_amt),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::{Outcome, Plan, SplitRule, Step, plan};
    use crate::{
        destinations::{BeneficiaryId, WalletId},
        shared::{amount::Amount, money::Money},
        splitting::{Allocation, Destination, Percentage, Priority, RuleId, RuleStatus},
    };

    fn kobo(amount: i64) -> Money {
        Money::from_kobo(amount).expect("valid")
    }

    fn naira(amount: i64) -> Money {
        kobo(amount * 100)
    }

    /// Rule `n`, sending to wallet `n`.
    fn rule(n: u128, priority: i64, allocation: Allocation) -> SplitRule {
        SplitRule {
            id: RuleId(Uuid::from_u128(n)),
            destination: Destination::Wallet(WalletId(Uuid::from_u128(n))),
            allocation,
            priority: Priority::parse(priority).expect("valid"),
            status: RuleStatus::Active,
        }
    }

    fn fixed(naira: i64) -> Allocation {
        Allocation::Fixed(Amount::from_kobo(naira * 100).expect("valid"))
    }

    fn fixed_kobo(kobo: i64) -> Allocation {
        Allocation::Fixed(Amount::from_kobo(kobo).expect("valid"))
    }

    /// 12.5% is `percent(1250)`.
    fn percent(basis_points: i64) -> Allocation {
        Allocation::Percentage(Percentage::from_basis_points(basis_points).expect("valid"))
    }

    fn salary(rules: &[SplitRule], naira: i64) -> Plan {
        let amount = self::naira(naira);
        plan(amount, amount, rules).expect("planned")
    }

    /// Which rules ran, in order, and what each got.
    fn outcomes(plan: &Plan) -> Vec<(u128, Outcome)> {
        let steps = plan.steps.iter();
        steps
            .map(|step| (step.rule.0.as_u128(), step.outcome))
            .collect()
    }

    fn sent(naira: i64) -> Outcome {
        Outcome::Allocated(self::naira(naira))
    }

    #[test]
    fn fixed_and_percentage_rules_share_a_salary() {
        // ₦250,000: ₦50,000 rent, 20% savings (₦50,000), ₦30,000 to Mum.
        let rules = [
            rule(1, 1, fixed(50_000)),
            rule(2, 2, percent(2_000)),
            rule(3, 3, fixed(30_000)),
        ];
        let plan = salary(&rules, 250_000);

        assert_eq!(
            outcomes(&plan),
            [(1, sent(50_000)), (2, sent(50_000)), (3, sent(30_000))]
        );
        assert_eq!(plan.remainder, naira(120_000));
    }

    #[test]
    fn rules_run_by_priority_then_by_age() {
        // Given in the order they were created: 1, 2, 3, 4.
        let rules = [
            rule(1, 5, fixed(10)),
            rule(2, 1, fixed(10)),
            rule(3, 5, fixed(10)),
            rule(4, 3, fixed(10)),
        ];
        let plan = salary(&rules, 100);

        let order: Vec<u128> = outcomes(&plan).iter().map(|(rule, _)| *rule).collect();
        assert_eq!(order, [2, 4, 1, 3]);
    }

    #[test]
    fn only_active_rules_run() {
        let paused = SplitRule {
            status: RuleStatus::Paused,
            ..rule(2, 1, fixed(10))
        };
        let draft = SplitRule {
            status: RuleStatus::Draft,
            ..rule(3, 1, fixed(10))
        };
        let plan = salary(&[rule(1, 2, fixed(10)), paused, draft], 100);

        assert_eq!(outcomes(&plan), [(1, sent(10))]);
        assert_eq!(plan.remainder, naira(90));
    }

    #[test]
    fn a_rule_that_does_not_fit_is_skipped_and_later_ones_still_run() {
        // ₦100: ₦70, then ₦50 doesn't fit in the ₦30 left, then ₦20 does.
        let rules = [
            rule(1, 1, fixed(70)),
            rule(2, 2, fixed(50)),
            rule(3, 3, fixed(20)),
        ];
        let plan = salary(&rules, 100);

        assert_eq!(
            outcomes(&plan),
            [
                (1, sent(70)),
                (
                    2,
                    Outcome::InsufficientFunds {
                        requested: naira(50),
                        available: naira(30),
                    }
                ),
                (3, sent(20)),
            ]
        );
        assert_eq!(plan.remainder, naira(10));
    }

    #[test]
    fn a_rule_is_never_partly_paid() {
        let plan = salary(&[rule(1, 1, fixed(101))], 100);

        assert_eq!(
            outcomes(&plan),
            [(
                1,
                Outcome::InsufficientFunds {
                    requested: naira(101),
                    available: naira(100),
                }
            )]
        );
        assert_eq!(plan.remainder, naira(100));
    }

    #[test]
    fn percentages_are_of_the_whole_salary_not_what_is_left() {
        // ₦1,000: ₦600 first, then 30% is ₦300 (of ₦1,000), which fits in the ₦400 left.
        let rules = [rule(1, 1, fixed(600)), rule(2, 2, percent(3_000))];
        let plan = salary(&rules, 1_000);

        assert_eq!(outcomes(&plan), [(1, sent(600)), (2, sent(300))]);
        assert_eq!(plan.remainder, naira(100));
    }

    #[test]
    fn a_percentage_must_still_fit_when_its_turn_comes() {
        // ₦1,000: ₦800 first, then 30% (₦300) doesn't fit in the ₦200 left.
        let rules = [rule(1, 1, fixed(800)), rule(2, 2, percent(3_000))];
        let plan = salary(&rules, 1_000);

        assert_eq!(
            outcomes(&plan)[1],
            (
                2,
                Outcome::InsufficientFunds {
                    requested: naira(300),
                    available: naira(200),
                }
            )
        );
        assert_eq!(plan.remainder, naira(200));
    }

    #[test]
    fn shares_round_down_and_the_kobo_left_over_stays() {
        // 33.33% of 100 kobo is 33.33 kobo: three rules get 33 each, and 1 kobo is left.
        let rules = [
            rule(1, 1, percent(3_333)),
            rule(2, 1, percent(3_333)),
            rule(3, 1, percent(3_333)),
        ];
        let amount = kobo(100);
        let plan = plan(amount, amount, &rules).expect("planned");

        let each = Outcome::Allocated(kobo(33));
        assert_eq!(outcomes(&plan), [(1, each), (2, each), (3, each)]);
        assert_eq!(plan.remainder, kobo(1));
    }

    #[test]
    fn a_share_that_rounds_to_nothing_moves_nothing() {
        // 0.01% of 50 kobo is half a kobo.
        let amount = kobo(50);
        let plan = plan(amount, amount, &[rule(1, 1, percent(1))]).expect("planned");

        assert_eq!(outcomes(&plan), [(1, Outcome::TooSmall)]);
        assert_eq!(plan.remainder, kobo(50));
    }

    #[test]
    fn rules_over_one_hundred_percent_never_take_more_than_there_is() {
        // 60% + 60%: the second doesn't fit.
        let rules = [rule(1, 1, percent(6_000)), rule(2, 2, percent(6_000))];
        let plan = salary(&rules, 1_000);

        assert_eq!(outcomes(&plan)[0], (1, sent(600)));
        assert!(matches!(
            outcomes(&plan)[1],
            (2, Outcome::InsufficientFunds { .. })
        ));
        assert_eq!(plan.remainder, naira(400));
    }

    #[test]
    fn everything_can_go_and_then_nothing_is_left() {
        let rules = [rule(1, 1, percent(10_000))];
        let plan = salary(&rules, 1_000);

        assert_eq!(outcomes(&plan), [(1, sent(1_000))]);
        assert_eq!(plan.remainder, kobo(0));
    }

    #[test]
    fn run_now_splits_only_what_is_still_there() {
        // Percentages of the ₦400 still in the account, and only ₦400 to share.
        let rules = [rule(1, 1, percent(5_000)), rule(2, 2, fixed(300))];
        let left = naira(400);
        let plan = plan(left, left, &rules).expect("planned");

        assert_eq!(
            outcomes(&plan),
            [
                (1, sent(200)),
                (
                    2,
                    Outcome::InsufficientFunds {
                        requested: naira(300),
                        available: naira(200),
                    }
                ),
            ]
        );
        assert_eq!(plan.remainder, naira(200));
    }

    #[test]
    fn no_rules_leaves_the_whole_salary() {
        let plan = salary(&[], 1_000);
        assert_eq!(plan.steps, []);
        assert_eq!(plan.remainder, naira(1_000));
    }

    #[test]
    fn each_step_keeps_its_destination() {
        let mum = Destination::Beneficiary(BeneficiaryId(Uuid::from_u128(9)));
        let to_mum = SplitRule {
            destination: mum,
            ..rule(1, 1, fixed_kobo(1))
        };
        let plan = salary(&[to_mum], 1);

        assert_eq!(
            plan.steps,
            [Step {
                rule: to_mum.id,
                destination: mum,
                outcome: Outcome::Allocated(kobo(1)),
            }]
        );
    }

    #[test]
    fn what_is_sent_plus_what_is_left_is_always_the_salary() {
        // Many mixes of rules and salaries: no kobo is ever made up or lost.
        let mixes = [
            vec![rule(1, 1, percent(3_333)), rule(2, 2, fixed_kobo(7))],
            vec![rule(1, 3, percent(9_999)), rule(2, 1, percent(1))],
            vec![rule(1, 1, fixed_kobo(1)), rule(2, 1, percent(5_000))],
        ];
        for rules in &mixes {
            for amount in [0, 1, 2, 99, 100, 101, 12_345_678, 10_000_000_000_000] {
                let amount = kobo(amount);
                let plan = plan(amount, amount, rules).expect("planned");
                let sent = plan.steps.iter().filter_map(|step| match step.outcome {
                    Outcome::Allocated(money) => Some(money),
                    _ => None,
                });
                let total = sent.fold(plan.remainder, |total, money| {
                    total.checked_add(money).expect("small")
                });
                assert_eq!(total, amount, "{amount:?} with {rules:?}");
            }
        }
    }
}
