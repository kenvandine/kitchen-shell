//! Client for the homelab shopping list app's REST API (v1).

use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub quantity: String,
    #[serde(default)]
    pub checked: bool,
}

/// What adding an item did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    #[serde(rename = "added")]
    New,
    /// Already there and still to buy.
    Exists,
    /// It had been checked off, and is back on the list.
    Restored,
}

#[derive(Debug)]
pub enum Error {
    /// No answer: server down, wrong address, no network.
    Unreachable(String),
    /// The app answered with an error, in its own words.
    Refused(String),
}

type Result<T> = std::result::Result<T, Error>;

pub struct Client {
    agent: ureq::Agent,
    base: String,
}

impl Client {
    /// `url` is the app's base URL, without `/api/v1`.
    pub fn new(url: &str, ignore_tls_errors: bool) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .disable_verification(ignore_tls_errors)
            .build();
        let agent = ureq::Agent::config_builder()
            // Someone is standing there waiting for the answer.
            .timeout_global(Some(Duration::from_secs(5)))
            // Error bodies say what's wrong; don't discard them.
            .http_status_as_error(false)
            .tls_config(tls)
            .build()
            .into();
        Client {
            agent,
            base: format!("{}/api/v1/items", url.trim_end_matches('/')),
        }
    }

    pub fn add(&self, name: &str, quantity: &str) -> Result<Outcome> {
        #[derive(Deserialize)]
        struct Response {
            result: Outcome,
        }
        let mut body = serde_json::json!({ "name": name });
        // An empty quantity would wipe one that's already there.
        if !quantity.is_empty() {
            body["quantity"] = quantity.into();
        }
        let send = || self.agent.post(&self.base).send_json(&body);
        // Adding the same thing twice is harmless, so try again once.
        let response = send().or_else(|_| send());
        read::<Response>(response).map(|r| r.result)
    }

    /// Items still to buy.
    pub fn to_buy(&self) -> Result<Vec<Item>> {
        self.items(&[("checked", "false")])
    }

    /// Items whose name matches, best match first.
    pub fn find(&self, name: &str) -> Result<Vec<Item>> {
        self.items(&[("name", name)])
    }

    fn items(&self, query: &[(&str, &str)]) -> Result<Vec<Item>> {
        #[derive(Deserialize)]
        struct Response {
            items: Vec<Item>,
        }
        let request = self
            .agent
            .get(&self.base)
            .query_pairs(query.iter().copied());
        read::<Response>(request.call()).map(|r| r.items)
    }

    pub fn check_off(&self, id: &str) -> Result<()> {
        let request = self.agent.patch(format!("{}/{id}", self.base));
        accept(request.send_json(serde_json::json!({ "checked": true }))).map(drop)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        accept(self.agent.delete(format!("{}/{id}", self.base)).call()).map(drop)
    }

    /// Returns how many were removed.
    pub fn clear_bought(&self) -> Result<u32> {
        self.clear("checked")
    }

    pub fn clear_all(&self) -> Result<u32> {
        self.clear("all")
    }

    fn clear(&self, which: &str) -> Result<u32> {
        #[derive(Deserialize)]
        struct Response {
            removed: u32,
        }
        let request = self.agent.delete(&self.base).query(which, "true");
        read::<Response>(request.call()).map(|r| r.removed)
    }
}

type Response = ureq::http::Response<ureq::Body>;

fn accept(response: std::result::Result<Response, ureq::Error>) -> Result<Response> {
    let mut response = response.map_err(|e| Error::Unreachable(e.to_string()))?;
    if response.status().is_success() {
        return Ok(response);
    }
    #[derive(Deserialize)]
    struct Body {
        error: String,
    }
    let status = response.status();
    Err(match response.body_mut().read_json::<Body>() {
        Ok(body) => Error::Refused(body.error),
        // Not the app's own error, so probably a proxy in front of it.
        Err(_) => Error::Unreachable(format!("HTTP {status}")),
    })
}

fn read<T: serde::de::DeserializeOwned>(
    response: std::result::Result<Response, ureq::Error>,
) -> Result<T> {
    accept(response)?
        .body_mut()
        .read_json()
        .map_err(|e| Error::Unreachable(format!("unexpected answer: {e}")))
}
