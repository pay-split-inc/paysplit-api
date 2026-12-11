use application::{
    Unavailable,
    identity::profile::{Profile, Profiles},
};
use domain::identity::{Country, Phone, UserId};

use crate::postgres::AppPool;

#[derive(Debug, Clone)]
pub struct PostgresProfiles(pub AppPool);

type Row = (String, String, String, Option<String>, Option<String>);

impl Profiles for PostgresProfiles {
    async fn own(&self, user: UserId) -> Result<Option<Profile>, Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        let row: Option<Row> = sqlx::query_as(
            "SELECT email::text, first_name, last_name, country, phone FROM users WHERE id = $1",
        )
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Unavailable::new)?;

        Ok(
            row.map(|(email, first_name, last_name, country, phone)| Profile {
                id: user,
                email,
                first_name,
                last_name,
                country,
                phone,
            }),
        )
    }

    async fn set_contact(
        &self,
        user: UserId,
        country: &Country,
        phone: &Phone,
    ) -> Result<(), Unavailable> {
        let mut tx = self.0.begin(user).await.map_err(Unavailable::new)?;
        sqlx::query("UPDATE users SET country = $2, phone = $3, updated_at = now() WHERE id = $1")
            .bind(user.0)
            .bind(country.as_str())
            .bind(phone.as_str())
            .execute(&mut *tx)
            .await
            .map_err(Unavailable::new)?;
        tx.commit().await.map_err(Unavailable::new)
    }
}
