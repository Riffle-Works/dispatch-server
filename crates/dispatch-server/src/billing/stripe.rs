//! The real Stripe client: Checkout for a new subscription, the billing
//! portal for an existing customer, and seat changes by updating the
//! subscription item's quantity with proration, and cancelling a deleted
//! team's subscription at once. Form-encoded calls to the
//! REST API with the secret key; nothing else of Stripe's is used.
//!
//! Docs: <https://docs.stripe.com/billing/subscriptions/quantities>,
//! <https://docs.stripe.com/api/checkout/sessions/create>,
//! <https://docs.stripe.com/payments/checkout/custom-components>,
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

/// What Checkout is asked for: a subscription for `seats` seats, with the
/// terms linked above its pay button.
fn checkout_form(
    price: &str,
    team: &str,
    seats: u32,
    return_url: &str,
    terms_url: &str,
) -> [(&'static str, String); 8] {
    [
        ("mode", "subscription".to_owned()),
        ("line_items[0][price]", price.to_owned()),
        ("line_items[0][quantity]", seats.max(1).to_string()),
        ("client_reference_id", team.to_owned()),
        ("subscription_data[metadata][team]", team.to_owned()),
        (
            "custom_text[submit][message]",
            format!("By subscribing you accept the [terms of service]({terms_url})."),
        ),
        ("success_url", format!("{return_url}?paid=1")),
        ("cancel_url", return_url.to_owned()),
    ]
}

/// A new seat count for a subscription's item. Zero is sent as zero: the
/// subscription stays and charges nothing.
fn seats_form(item: &str, seats: u32) -> [(&'static str, String); 3] {
    [
        ("items[0][id]", item.to_owned()),
        ("items[0][quantity]", seats.to_string()),
        ("proration_behavior", "create_prorations".to_owned()),
    ]
}

impl Billing for Stripe {
    fn checkout<'a>(
        &'a self,
        team: &'a str,
        seats: u32,
        return_url: &'a str,
        terms_url: &'a str,
    ) -> Pending<'a, String> {
        Box::pin(async move {
            let form = checkout_form(&self.price, team, seats, return_url, terms_url);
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
            self.post(
                &format!("/subscriptions/{subscription}"),
                &seats_form(item, seats),
            )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn field<'a>(form: &'a [(&str, String)], name: &str) -> &'a str {
        form.iter()
            .find(|(k, _)| *k == name)
            .map_or("", |(_, v)| v.as_str())
    }

    #[test]
    fn checkout_links_the_terms_and_names_the_team_and_seats() {
        let form = checkout_form(
            "price_1",
            "team_1",
            4,
            "https://dispatch.example/teams/team_1",
            "https://dispatch.example/terms",
        );
        assert_eq!(
            field(&form, "custom_text[submit][message]"),
            "By subscribing you accept the [terms of service](https://dispatch.example/terms)."
        );
        assert_eq!(field(&form, "line_items[0][quantity]"), "4");
        assert_eq!(field(&form, "client_reference_id"), "team_1");
        assert_eq!(field(&form, "subscription_data[metadata][team]"), "team_1");
    }

    #[test]
    fn a_team_that_pays_for_no_seats_is_set_to_zero_not_one() {
        assert_eq!(field(&seats_form("si_1", 0), "items[0][quantity]"), "0");
        assert_eq!(field(&seats_form("si_1", 5), "items[0][quantity]"), "5");
    }
}
