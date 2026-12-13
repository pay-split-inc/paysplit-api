use application::{
    Unavailable,
    splitting::rules::{Rule, RuleDetails, RuleError, Rules},
};
use domain::{
    destinations::{BeneficiaryId, WalletId},
    identity::UserId,
    shared::amount::Amount,
    splitting::{Allocation, Destination, Percentage, Priority, RuleId, RuleName, RuleStatus},
};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use super::columns;
use crate::postgres::{AppPool, one_at_a_time};

#[derive(Debug, Clone)]
pub struct PostgresRules(pub AppPool);

impl Rules for PostgresRules {
    async fn create(
        &self,
        user: UserId,
        destination: Destination,
        details: &RuleDetails,
    ) -> Result<Rule, RuleError> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        // So the destination can't be removed while we add a rule to it.
        one_at_a_time(&mut tx, user).await?;

        let (wallet, beneficiary) = columns(destination);
        let (kobo, points) = amounts(details.allocation);
        let id: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO split_rules (user_id, name, wallet_id, beneficiary_id, fixed_kobo,
                                      basis_points, priority)
             SELECT $1, $2, $3, $4, $5, $6, $7
             WHERE EXISTS (SELECT FROM wallets
                           WHERE id = $3 AND user_id = $1 AND removed_at IS NULL)
                OR EXISTS (SELECT FROM beneficiaries
                           WHERE id = $4 AND user_id = $1 AND removed_at IS NULL)
             RETURNING id",
        )
        .bind(user.0)
        .bind(details.name.as_str())
        .bind(wallet)
        .bind(beneficiary)
        .bind(kobo)
        .bind(points)
        .bind(i16::from(details.priority.get()))
        .fetch_optional(&mut *tx)
        .await
        .map_err(refused)?;

        let id = RuleId(id.ok_or(RuleError::NoSuchDestination)?);

        let rule = read(&mut tx, user, id).await?;
        
        tx.commit().await.map_err(Unavailable::new)?;
        Ok(rule)
    }

    async fn list(&self, user: UserId) -> Result<Vec<Rule>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;

        let rows = rows(&mut tx, user, None).await?;

        rows.into_iter().map(Row::rule).collect()
    }

    async fn find(&self, user: UserId, rule: RuleId) -> Result<Rule, RuleError> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;

        read(&mut tx, user, rule).await
    }

    async fn update(
        &self,
        user: UserId,
        rule: RuleId,
        details: &RuleDetails,
    ) -> Result<Rule, RuleError> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        let (kobo, points) = amounts(details.allocation);
        sqlx::query(
            "UPDATE split_rules SET name = $3, fixed_kobo = $4, basis_points = $5, priority = $6,
                    updated_at = now()
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL",
        )
        .bind(rule.0)
        .bind(user.0)
        .bind(details.name.as_str())
        .bind(kobo)
        .bind(points)
        .bind(i16::from(details.priority.get()))
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let rule = read(&mut tx, user, rule).await?;
        tx.commit().await.map_err(Unavailable::new)?;
        Ok(rule)
    }

    async fn activate(&self, user: UserId, rule: RuleId) -> Result<Rule, RuleError> {
        self.set_status(user, rule, RuleStatus::Active).await
    }

    async fn pause(&self, user: UserId, rule: RuleId) -> Result<Rule, RuleError> {
        self.set_status(user, rule, RuleStatus::Paused).await
    }

    async fn remove(&self, user: UserId, rule: RuleId) -> Result<(), RuleError> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        let removed = sqlx::query(
            "UPDATE split_rules SET removed_at = now()
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL",
        )
        .bind(rule.0)
        .bind(user.0)
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)?;

        if removed.rows_affected() == 0 {
            return Err(RuleError::NotFound);
        }
        Ok(())
    }
}

impl PostgresRules {
    /// Setting the status it already has changes nothing.
    async fn set_status(
        &self,
        user: UserId,
        rule: RuleId,
        status: RuleStatus,
    ) -> Result<Rule, RuleError> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        sqlx::query(
            "UPDATE split_rules SET status = $3, updated_at = now()
             WHERE id = $1 AND user_id = $2 AND removed_at IS NULL AND status <> $3
               AND NOT (status = 'draft' AND $3 = 'paused')",
        )
        .bind(rule.0)
        .bind(user.0)
        .bind(status.as_str())
        .execute(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        let rule = read(&mut tx, user, rule).await?;
        tx.commit().await.map_err(Unavailable::new)?;
        if rule.status == status {
            Ok(rule)
        } else {
            Err(RuleError::NotActive)
        }
    }
}

/// `fixed_kobo` and `basis_points`.
fn amounts(allocation: Allocation) -> (Option<i64>, Option<i32>) {
    match allocation {
        Allocation::Fixed(amount) => (Some(amount.kobo()), None),
        // At most 10,000, so it always fits.
        Allocation::Percentage(share) => (None, i32::try_from(share.basis_points()).ok()),
    }
}

/// Postgres doesn't allow it, so this shouldn't happen.
#[derive(Debug, thiserror::Error)]
#[error("a saved rule has no destination or amount, or two")]
struct BrokenRule;

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    wallet_id: Option<Uuid>,
    beneficiary_id: Option<Uuid>,
    fixed_kobo: Option<i64>,
    basis_points: Option<i32>,
    priority: i16,
    status: String,
    created_at: OffsetDateTime,
    destination_name: String,
    destination_category: String,
}

impl Row {
    fn rule(self) -> Result<Rule, Unavailable> {
        let broken = || Unavailable::new(BrokenRule);
        let destination = match (self.wallet_id, self.beneficiary_id) {
            (Some(id), None) => Destination::Wallet(WalletId(id)),
            (None, Some(id)) => Destination::Beneficiary(BeneficiaryId(id)),
            _ => return Err(broken()),
        };
        let allocation = match (self.fixed_kobo, self.basis_points) {
            (Some(kobo), None) => {
                Allocation::Fixed(Amount::from_kobo(kobo).map_err(Unavailable::new)?)
            }
            (None, Some(points)) => {
                let share = Percentage::from_basis_points(points.into());
                Allocation::Percentage(share.map_err(Unavailable::new)?)
            }
            _ => return Err(broken()),
        };
        Ok(Rule {
            id: RuleId(self.id),
            details: RuleDetails {
                name: RuleName::parse(&self.name).map_err(Unavailable::new)?,
                allocation,
                priority: Priority::parse(self.priority.into()).map_err(Unavailable::new)?,
            },
            destination,
            destination_name: self.destination_name,
            destination_category: self.destination_category,
            status: RuleStatus::parse(&self.status).map_err(Unavailable::new)?,
            created_at: self.created_at,
        })
    }
}

/// All of a user's rules, or only one.
async fn rows(
    db: &mut PgConnection,
    user: UserId,
    only: Option<RuleId>,
) -> Result<Vec<Row>, Unavailable> {
    sqlx::query_as(
        "SELECT r.*, coalesce(w.name, b.name) AS destination_name,
                coalesce(w.category, b.category) AS destination_category
         FROM split_rules r
         LEFT JOIN wallets w ON w.id = r.wallet_id
         LEFT JOIN beneficiaries b ON b.id = r.beneficiary_id
         WHERE r.user_id = $1 AND r.removed_at IS NULL AND ($2::uuid IS NULL OR r.id = $2)
         ORDER BY r.priority, r.created_at, r.id",
    )
    .bind(user.0)
    .bind(only.map(|rule| rule.0))
    .fetch_all(db)
    .await
    .map_err(Unavailable::new)
}

async fn read(db: &mut PgConnection, user: UserId, rule: RuleId) -> Result<Rule, RuleError> {
    let found = rows(db, user, Some(rule)).await?.pop();
    Ok(found.ok_or(RuleError::NotFound)?.rule()?)
}

/// Why Postgres wouldn't save it.
fn refused(err: sqlx::Error) -> RuleError {
    let constraint = err.as_database_error().and_then(|err| err.constraint());
    if let Some("split_rules_one_per_wallet" | "split_rules_one_per_beneficiary") = constraint {
        return RuleError::DestinationTaken;
    }
    Unavailable::new(err).into()
}

#[cfg(test)]
mod tests {
    use application::destinations::{
        beneficiaries::{Beneficiaries, BeneficiaryError},
        wallets::{WalletDetails, WalletError, Wallets},
    };
    use domain::destinations::{WalletCategory, WalletName};
    use sqlx::PgPool;

    use super::{
        Allocation, Amount, AppPool, BeneficiaryId, Destination, Percentage, PostgresRules,
        Priority, RuleDetails, RuleError, RuleId, RuleName, RuleStatus, Rules, UserId, Uuid,
        WalletId, one_at_a_time,
    };
    use crate::{
        destinations::{PostgresBeneficiaries, PostgresWallets},
        postgres::{SystemPool, log_in},
    };

    struct Setup {
        rules: PostgresRules,
        wallets: PostgresWallets,
        beneficiaries: PostgresBeneficiaries,
        pool: PgPool,
    }

    impl Setup {
        async fn new(pool: PgPool) -> Self {
            let app = AppPool::new(log_in(&pool, "paysplit_app").await);
            let system = SystemPool::for_tests(&pool).await;
            Self {
                rules: PostgresRules(app.clone()),
                wallets: PostgresWallets::new(app.clone(), system, 9),
                beneficiaries: PostgresBeneficiaries::new(app, 9),
                pool,
            }
        }

        async fn user(&self) -> UserId {
            let id = "INSERT INTO users (email, first_name, last_name)
                      VALUES (gen_random_uuid() || '@x.com', 'Ada', 'Obi') RETURNING id";
            let id = sqlx::query_scalar(id).fetch_one(&self.pool).await;
            UserId(id.expect("added"))
        }

        async fn wallet(&self, user: UserId, name: &str) -> WalletId {
            let details = WalletDetails {
                name: WalletName::parse(name).expect("valid"),
                category: WalletCategory::Rent,
                target: None,
                description: None,
            };
            let made = self.wallets.create(user, &details).await;
            made.expect("made").id
        }

        async fn beneficiary(&self, user: UserId) -> BeneficiaryId {
            let id = "INSERT INTO beneficiaries (user_id, name, category, bank_code, bank_name,
                                                 account_number, account_name)
                      VALUES ($1, 'Mum', 'family', '044', 'Access', '0690000031', 'Forrest')
                      RETURNING id";
            let id = sqlx::query_scalar(id).bind(user.0);
            BeneficiaryId(id.fetch_one(&self.pool).await.expect("added"))
        }
    }

    fn details(name: &str, priority: i64) -> RuleDetails {
        RuleDetails {
            name: RuleName::parse(name).expect("valid"),
            allocation: Allocation::Fixed(Amount::from_kobo(500).expect("valid")),
            priority: Priority::parse(priority).expect("valid"),
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_rule_is_private_to_its_owner(pool: PgPool) {
        let all = Setup::new(pool).await;
        let (ada, obi) = (all.user().await, all.user().await);
        let wallet = Destination::Wallet(all.wallet(ada, "Rent").await);
        let mum = Destination::Beneficiary(all.beneficiary(ada).await);
        let (rules, new) = (&all.rules, details("Mine", 1));

        // Obi can't send money to Ada's places, or anyone to nowhere.
        for (user, place) in [
            (obi, wallet),
            (obi, mum),
            (ada, Destination::Wallet(WalletId(Uuid::new_v4()))),
        ] {
            let refused = rules.create(user, place, &new).await;
            assert!(matches!(refused, Err(RuleError::NoSuchDestination)));
        }

        let id = rules.create(ada, wallet, &new).await.expect("made").id;
        assert_eq!(rules.list(ada).await.expect("read").len(), 1);
        assert_eq!(rules.list(obi).await.expect("read").len(), 0);
        for refused in [
            rules.find(obi, id).await.err(),
            rules.update(obi, id, &new).await.err(),
            rules.activate(obi, id).await.err(),
            rules.pause(obi, id).await.err(),
            rules.remove(obi, id).await.err(),
            rules.find(ada, RuleId(Uuid::new_v4())).await.err(),
        ] {
            assert!(matches!(refused, Some(RuleError::NotFound)));
        }
        let still = rules.find(ada, id).await.expect("found");
        assert_eq!(still.status, RuleStatus::Draft);

        // Postgres alone would also have stopped it.
        let mut tx = all.rules.0.begin(obi).await.expect("begun");
        let changed = sqlx::query("UPDATE split_rules SET status = 'active'");
        let changed = changed.execute(&mut *tx).await.expect("allowed");
        assert_eq!(changed.rows_affected(), 0);
        let stolen = "UPDATE split_rules SET wallet_id = NULL";
        assert!(sqlx::query(stolen).execute(&mut *tx).await.is_err());
        let Destination::Wallet(hers) = wallet else {
            unreachable!()
        };
        let planted = "INSERT INTO split_rules (user_id, name, wallet_id, fixed_kobo, priority)
                       VALUES ($1, 'x', $2, 5, 1)";
        let planted = sqlx::query(planted).bind(obi.0).bind(hers.0);
        assert!(planted.execute(&all.pool).await.is_err());
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn rules_come_in_the_order_they_run(pool: PgPool) {
        let all = Setup::new(pool).await;
        let ada = all.user().await;
        for (name, priority) in [("c", 5), ("a", 1), ("d", 5), ("b", 2), ("e", 10)] {
            let wallet = Destination::Wallet(all.wallet(ada, name).await);
            let details = details(name, priority);
            let made = all.rules.create(ada, wallet, &details).await;
            made.expect("made");
        }
        let rules = all.rules.list(ada).await.expect("read");
        let names: Vec<_> = rules.iter().map(|rule| &*rule.destination_name).collect();
        assert_eq!(names, ["a", "b", "c", "d", "e"]);
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_place_has_one_rule(pool: PgPool) {
        let all = Setup::new(pool).await;
        let ada = all.user().await;
        for place in [
            Destination::Wallet(all.wallet(ada, "Rent").await),
            Destination::Beneficiary(all.beneficiary(ada).await),
        ] {
            let (first, second) = (details("First", 1), details("Second", 2));
            let (first, second) = tokio::join!(
                all.rules.create(ada, place, &first),
                all.rules.create(ada, place, &second),
            );
            let (made, refused) = match (first, second) {
                (Ok(made), Err(refused)) | (Err(refused), Ok(made)) => (made, refused),
                other => panic!("{other:?}"),
            };
            assert!(matches!(refused, RuleError::DestinationTaken));

            // Removing it makes room for another.
            all.rules.remove(ada, made.id).await.expect("removed");
            let again = all.rules.remove(ada, made.id).await;
            assert!(matches!(again, Err(RuleError::NotFound)));
            let new = all.rules.create(ada, place, &details("New", 1)).await;
            new.expect("made");
        }
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_rule_starts_off_and_can_be_paused(pool: PgPool) {
        let all = Setup::new(pool).await;
        let (ada, rules) = (all.user().await, &all.rules);
        let wallet = Destination::Wallet(all.wallet(ada, "Rent").await);
        let rule = rules.create(ada, wallet, &details("Rent", 1)).await;
        let rule = rule.expect("made");
        assert_eq!(rule.status, RuleStatus::Draft);

        let early = rules.pause(ada, rule.id).await;
        assert!(matches!(early, Err(RuleError::NotActive)));
        // Each twice: the second changes nothing.
        for _ in 0..2 {
            let on = rules.activate(ada, rule.id).await.expect("active");
            assert_eq!(on.status, RuleStatus::Active);
        }
        for _ in 0..2 {
            let off = rules.pause(ada, rule.id).await.expect("paused");
            assert_eq!(off.status, RuleStatus::Paused);
        }
        rules.activate(ada, rule.id).await.expect("active again");

        // Changing it leaves it on.
        let share = Percentage::from_basis_points(1_250).expect("valid");
        let new = RuleDetails {
            allocation: Allocation::Percentage(share),
            ..details("New", 9)
        };
        let changed = rules.update(ada, rule.id, &new).await.expect("changed");
        assert_eq!(changed.status, RuleStatus::Active);
        assert_eq!(changed.details.allocation, Allocation::Percentage(share));
        assert_eq!(changed.details.priority.get(), 9);
    }

    #[sqlx::test(migrations = "../../migrations")]
    async fn a_place_with_a_rule_stays(pool: PgPool) {
        let all = Setup::new(pool).await;
        let ada = all.user().await;
        let (wallet, mum) = (all.wallet(ada, "Rent").await, all.beneficiary(ada).await);
        let mut made = vec![];
        for place in [Destination::Wallet(wallet), Destination::Beneficiary(mum)] {
            let rule = all.rules.create(ada, place, &details("x", 1)).await;
            made.push(rule.expect("made").id);
        }

        let refused = all.wallets.remove(ada, wallet).await;
        assert!(matches!(refused, Err(WalletError::HasRule)));
        let refused = all.beneficiaries.remove(ada, mum).await;
        assert!(matches!(refused, Err(BeneficiaryError::HasRule)));

        for rule in made {
            all.rules.remove(ada, rule).await.expect("removed");
        }
        all.wallets.remove(ada, wallet).await.expect("removed");
        all.beneficiaries.remove(ada, mum).await.expect("removed");
        for gone in [Destination::Wallet(wallet), Destination::Beneficiary(mum)] {
            let refused = all.rules.create(ada, gone, &details("x", 1)).await;
            assert!(matches!(refused, Err(RuleError::NoSuchDestination)));
        }
    }

    /// Adding a rule to a wallet while it's being removed must not leave a rule that
    /// sends money nowhere.
    #[sqlx::test(migrations = "../../migrations")]
    async fn adding_a_rule_waits_for_a_removal(pool: PgPool) {
        let all = Setup::new(pool).await;
        let ada = all.user().await;
        let wallet = all.wallet(ada, "Rent").await;

        let mut removal = all.pool.begin().await.expect("begun");
        one_at_a_time(&mut removal, ada).await.expect("locked");
        sqlx::query("UPDATE wallets SET removed_at = now()")
            .execute(&mut *removal)
            .await
            .expect("removed");

        let rules = all.rules.clone();
        let adding = tokio::spawn(async move {
            let place = Destination::Wallet(wallet);
            rules.create(ada, place, &details("x", 1)).await
        });
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(!adding.is_finished(), "it didn't wait");
        removal.commit().await.expect("committed");
        let added = adding.await.expect("finished");
        assert!(matches!(added, Err(RuleError::NoSuchDestination)));
    }
}
