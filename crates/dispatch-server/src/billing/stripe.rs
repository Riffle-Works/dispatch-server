//! The real Stripe client: Checkout for a new subscription, the billing
//! portal for an existing customer, and seat changes by updating the
//! subscription item's quantity with proration, and cancelling a deleted
//! team's subscription at once. Form-encoded calls to the
//! REST API with the secret key; nothing else of Stripe's is used.
//!
//! Docs: <https://docs.stripe.com/billing/subscriptions/quantities>,
//! <https://docs.stripe.com/api/checkout/sessions/create>,
//! <https://docs.stripe.com/api/customer_portal/sessions/create>,
//! <https://docs.stripe.com/api/subscriptions/cancel>.

use serde::Deserialize;

use super::{Billing, Pending};

const API: &str = "https://api.stripe.com/v1";

#[derive(Debug)]
pub struct Stripe {
    secret_key: String,
    price: String,
    webhook_secret: String,
    http: reqwest::Client,
}

impl Stripe {
    /// From `STRIPE_SECRET_KEY`, `STRIPE_PRICE_ID` and
    /// `STRIPE_WEBHOOK_SECRET`; `None` unless all three are set.
    pub fn from_env() -> Option<Stripe> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        Some(Stripe {
            secret_key: var("STRIPE_SECRET_KEY")?,
            price: var("STRIPE_PRICE_ID")?,
            webhook_secret: var("STRIPE_WEBHOOK_SECRET")?,
            http: crate::auth::http_client(),
        })
    }

    async fn post(&self, path: &str, form: &[(&str, String)]) -> Result<Url, String> {
        self.call(reqwest::Method::POST, path, form).await
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        form: &[(&str, String)],
    ) -> Result<Url, String> {
        let res = self
            .http
            .request(method, format!("{API}{path}"))
            .basic_auth(&self.secret_key, None::<&str>)
            .form(form)
            .send()
            .await
            .map_err(|e| format!("Stripe: {}", e.without_url()))?;
        let status = res.status();
        let body: Url = res
            .json()
            .await
            .map_err(|_| "Stripe: an unreadable answer".to_owned())?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(format!("Stripe refused {path}: {status}"))
        }
    }
}

/// The part of Stripe's answers the server reads.
#[derive(Deserialize)]
struct Url {
    url: Option<String>,
}

impl Billing for Stripe {
    fn checkout<'a>(
        &'a self,
        team: &'a str,
        seats: u32,
        return_url: &'a str,
    ) -> Pending<'a, String> {
        Box::pin(async move {
            let form = [
                ("mode", "subscription".to_owned()),
                ("line_items[0][price]", self.price.clone()),
                ("line_items[0][quantity]", seats.max(1).to_string()),
                ("client_reference_id", team.to_owned()),
                ("subscription_data[metadata][team]", team.to_owned()),
                ("success_url", format!("{return_url}?paid=1")),
                ("cancel_url", return_url.to_owned()),
            ];
            self.post("/checkout/sessions", &form)
                .await?
                .url
                .ok_or_else(|| "Stripe gave no checkout address".to_owned())
        })
    }

    fn portal<'a>(&'a self, customer: &'a str, return_url: &'a str) -> Pending<'a, String> {
        Box::pin(async move {
            let form = [
                ("customer", customer.to_owned()),
                ("return_url", return_url.to_owned()),
            ];
            self.post("/billing_portal/sessions", &form)
                .await?
                .url
                .ok_or_else(|| "Stripe gave no portal address".to_owned())
        })
    }

    fn set_seats<'a>(
        &'a self,
        subscription: &'a str,
        item: &'a str,
        seats: u32,
    ) -> Pending<'a, ()> {
        Box::pin(async move {
            let form = [
                ("items[0][id]", item.to_owned()),
                ("items[0][quantity]", seats.max(1).to_string()),
                ("proration_behavior", "create_prorations".to_owned()),
            ];
            self.post(&format!("/subscriptions/{subscription}"), &form)
                .await
                .map(|_| ())
        })
    }

    fn cancel<'a>(&'a self, subscription: &'a str) -> Pending<'a, ()> {
        Box::pin(async move {
            self.call(
                reqwest::Method::DELETE,
                &format!("/subscriptions/{subscription}"),
                &[],
            )
            .await
            .map(|_| ())
        })
    }

    fn webhook_secret(&self) -> &str {
        &self.webhook_secret
    }
}
