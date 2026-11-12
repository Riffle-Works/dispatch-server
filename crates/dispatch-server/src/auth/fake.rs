//! A provider that calls nothing: the code is `subject:login`. For tests,
//! and for the dev sign-in on a server that is not public.

use super::{Pending, Provider, with_query};
use crate::accounts::Identity;

#[derive(Debug, Clone, Copy)]
pub struct Fake {
    pub name: &'static str,
}

impl Provider for Fake {
    fn name(&self) -> &'static str {
        self.name
    }

    fn label(&self) -> &'static str {
        "a test account"
    }

    /// Straight back to the callback; the test supplies the code.
    fn authorize_url(&self, state: &str, _challenge: &str, redirect_uri: &str) -> String {
        with_query(redirect_uri, &[("state", state)])
    }

    fn identify<'a>(&'a self, code: &'a str, _: &'a str, _: &'a str) -> Pending<'a> {
        let name = self.name;
        Box::pin(async move {
            let (subject, login) = code
                .split_once(':')
                .ok_or_else(|| "a fake code is `subject:login`".to_owned())?;
            Ok(Identity {
                provider: name.into(),
                subject: subject.into(),
                login: login.into(),
                name: None,
            })
        })
    }
}
