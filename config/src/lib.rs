//! Configuration model for kitchen-shell.
//!
//! Everything the appliance shows comes from snap config, never from
//! hardcoded URLs. The snap's configure hook collects the raw values with
//! `snapctl get -d <key>` (one JSON object per key), feeds them to
//! `kitchen-config normalize`, and writes the normalized result to
//! `$SNAP_DATA/config.json`, which the shell watches and live-reloads.
//!
//! Validation happens here, in the hook, so a bad `snap set` is rejected
//! with a readable error instead of producing a half-working screen.
//!
//! Sites can be given in two shapes, whichever is handier:
//!
//! ```text
//! # one key at a time (a map keyed by site id)
//! snap set kitchen-shell sites.ha.name="Home Assistant" \
//!                        sites.ha.url=http://homeassistant.lan:8123
//!
//! # or all at once, as a JSON array (order = array order)
//! snap set kitchen-shell sites="$(cat sites.json)"
//! ```

pub mod voice_ipc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;

/// Top-level option keys the configure hook reads. Kept here so the hook
/// and the parser can't drift apart (`kitchen-config keys` prints them).
pub const KEYS: &[&str] = &[
    "sites",
    "default-site",
    "idle-timeout",
    "ignore-tls-errors",
    "zoom",
    "theme",
    "clock-format",
    "voice",
    "shopping-list",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Site {
    /// Stable identifier (map key, or `id` in the array form).
    pub id: String,
    /// Label shown on the tile and the rail.
    pub name: String,
    /// http(s) URL loaded in the site's web view.
    pub url: String,
    /// Optional icon: a symbolic icon name (`*-symbolic`), an absolute
    /// path to an image, or short text such as an emoji. When unset the
    /// site's favicon is used once it has loaded, falling back to the
    /// first letter of the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Per-site zoom; overrides the global `zoom`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ClockFormat {
    #[default]
    #[serde(rename = "24h")]
    H24,
    #[serde(rename = "12h")]
    H12,
}

/// How readily the wake word triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    Low,
    #[default]
    Medium,
    High,
}

/// Options of the `voice` service (`voice.<option>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct Voice {
    /// Off by default: a microphone that is always listening is opt-in.
    pub enabled: bool,
    /// Any short English phrase; no training needed.
    pub wake_word: String,
    pub wake_sensitivity: Sensitivity,
    /// ALSA device names, or `auto` for the first card that can do it.
    pub input_device: String,
    pub output_device: String,
    /// The microphone's own volume, as a percentage. `None` (`auto`) only
    /// raises it if it's low.
    pub input_volume: Option<u8>,
    /// Speak the replies (they're always shown on screen).
    pub spoken_replies: bool,
}

impl Default for Voice {
    fn default() -> Self {
        Voice {
            enabled: false,
            wake_word: "demeter".into(),
            wake_sensitivity: Sensitivity::default(),
            input_device: "auto".into(),
            output_device: "auto".into(),
            input_volume: None,
            spoken_replies: true,
        }
    }
}

/// The homelab shopping list app that voice commands manage.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct ShoppingList {
    /// Base URL; the REST API is at `<url>/api/v1`.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Config {
    pub sites: Vec<Site>,
    /// Site id opened at startup and returned to after `idle_timeout`.
    /// `None` means the launcher home screen plays that role.
    #[serde(default)]
    pub default_site: Option<String>,
    /// Minutes without a touch before returning to the default site/home.
    /// 0 disables.
    pub idle_timeout: u32,
    /// Accept self-signed/invalid TLS certificates. Homelab services often
    /// sit behind self-signed certs; off by default.
    pub ignore_tls_errors: bool,
    /// Global page zoom (1.0 = 100%).
    pub zoom: f64,
    pub theme: Theme,
    pub clock_format: ClockFormat,
    #[serde(default)]
    pub voice: Voice,
    #[serde(default)]
    pub shopping_list: ShoppingList,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            sites: Vec::new(),
            default_site: None,
            idle_timeout: 0,
            ignore_tls_errors: false,
            zoom: 1.0,
            theme: Theme::default(),
            clock_format: ClockFormat::default(),
            voice: Voice::default(),
            shopping_list: ShoppingList::default(),
        }
    }
}

impl Config {
    pub fn site(&self, id: &str) -> Option<&Site> {
        self.sites.iter().find(|s| s.id == id)
    }

    pub fn zoom_for(&self, site: &Site) -> f64 {
        site.zoom.unwrap_or(self.zoom)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

fn err<T>(msg: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError(msg.into()))
}

/// Parse the raw snap config document (the merged `snapctl get -d` output)
/// into a validated [`Config`].
pub fn from_snap_config(raw: &Map<String, Value>) -> Result<Config, ConfigError> {
    let mut cfg = Config::default();

    if let Some(v) = raw.get("sites") {
        cfg.sites = parse_sites(v)?;
    }
    if let Some(v) = raw.get("default-site") {
        let s = as_string(v, "default-site")?;
        cfg.default_site = if s.is_empty() { None } else { Some(s) };
    }
    if let Some(v) = raw.get("idle-timeout") {
        let n = as_f64(v, "idle-timeout")?;
        if !(0.0..=1440.0).contains(&n) || n.fract() != 0.0 {
            return err("idle-timeout must be a whole number of minutes between 0 and 1440");
        }
        cfg.idle_timeout = n as u32;
    }
    if let Some(v) = raw.get("ignore-tls-errors") {
        cfg.ignore_tls_errors = as_bool(v, "ignore-tls-errors")?;
    }
    if let Some(v) = raw.get("zoom") {
        cfg.zoom = parse_zoom(v, "zoom")?;
    }
    if let Some(v) = raw.get("theme") {
        cfg.theme = match as_string(v, "theme")?.as_str() {
            "dark" => Theme::Dark,
            "light" => Theme::Light,
            "system" => Theme::System,
            other => {
                return err(format!(
                    "theme must be dark, light or system (got {other:?})"
                ))
            }
        };
    }
    if let Some(v) = raw.get("clock-format") {
        cfg.clock_format = match as_string(v, "clock-format")?.as_str() {
            "24h" => ClockFormat::H24,
            "12h" => ClockFormat::H12,
            other => return err(format!("clock-format must be 24h or 12h (got {other:?})")),
        };
    }

    if let Some(v) = raw.get("voice") {
        cfg.voice = parse_voice(v)?;
    }
    if let Some(v) = raw.get("shopping-list") {
        for (key, value) in options(v, "shopping-list")? {
            match key.as_str() {
                "url" => {
                    let url = as_string(value, "shopping-list.url")?;
                    if !url.is_empty() {
                        validate_url("shopping-list.url", &url)?;
                        cfg.shopping_list.url = Some(url.trim_end_matches('/').to_string());
                    }
                }
                _ => {
                    return err(format!(
                        "shopping-list: unknown option {key:?} (expected url)"
                    ))
                }
            }
        }
    }

    if let Some(id) = &cfg.default_site {
        if cfg.site(id).is_none() {
            let known: Vec<&str> = cfg.sites.iter().map(|s| s.id.as_str()).collect();
            return err(format!(
                "default-site {id:?} is not a configured site (known: {})",
                if known.is_empty() {
                    "none".into()
                } else {
                    known.join(", ")
                }
            ));
        }
    }

    Ok(cfg)
}

/// Merge a stream of JSON objects (one per `snapctl get -d <key>` call)
/// into a single document. Later keys win.
pub fn merge_documents(input: &str) -> Result<Map<String, Value>, ConfigError> {
    let mut merged = Map::new();
    for doc in serde_json::Deserializer::from_str(input).into_iter::<Value>() {
        match doc {
            Ok(Value::Object(obj)) => merged.extend(obj),
            Ok(other) => return err(format!("expected a JSON object, got {other}")),
            Err(e) => return err(format!("invalid JSON from snapctl: {e}")),
        }
    }
    Ok(merged)
}

/// The fields of a nested option such as `voice.*`; unset ones are null.
fn options<'a>(
    v: &'a Value,
    key: &str,
) -> Result<impl Iterator<Item = (&'a String, &'a Value)>, ConfigError> {
    match v {
        Value::Object(map) => Ok(map.iter().filter(|(_, v)| !v.is_null())),
        _ => err(format!("{key} must be set per option, as {key}.<option>")),
    }
}

fn parse_voice(v: &Value) -> Result<Voice, ConfigError> {
    let mut voice = Voice::default();
    for (key, value) in options(v, "voice")? {
        let name = format!("voice.{key}");
        match key.as_str() {
            "enabled" => voice.enabled = as_bool(value, &name)?,
            "spoken-replies" => voice.spoken_replies = as_bool(value, &name)?,
            "wake-word" => voice.wake_word = parse_wake_word(&as_string(value, &name)?)?,
            "wake-sensitivity" => {
                voice.wake_sensitivity = match as_string(value, &name)?.as_str() {
                    "low" => Sensitivity::Low,
                    "medium" => Sensitivity::Medium,
                    "high" => Sensitivity::High,
                    other => {
                        return err(format!(
                            "{name} must be low, medium or high (got {other:?})"
                        ))
                    }
                }
            }
            "input-device" => voice.input_device = parse_device(value, &name)?,
            "output-device" => voice.output_device = parse_device(value, &name)?,
            "input-volume" => {
                voice.input_volume = match as_string(value, &name)?.as_str() {
                    "" | "auto" => None,
                    other => match other.parse() {
                        Ok(volume @ 0..=100) => Some(volume),
                        _ => {
                            return err(format!(
                                "{name} must be auto or a percentage, 0 to 100 (got {other:?})"
                            ))
                        }
                    },
                }
            }
            _ => {
                return err(format!(
                    "voice: unknown option {key:?} (expected enabled, wake-word, \
                     wake-sensitivity, input-device, input-volume, output-device, \
                     spoken-replies)"
                ))
            }
        }
    }
    Ok(voice)
}

fn parse_device(v: &Value, key: &str) -> Result<String, ConfigError> {
    let s = as_string(v, key)?;
    Ok(if s.is_empty() { "auto".into() } else { s })
}

/// The wake word model knows the English alphabet and nothing else, and
/// one short word would go off all day.
fn parse_wake_word(s: &str) -> Result<String, ConfigError> {
    let words: Vec<String> = s.split_whitespace().map(str::to_lowercase).collect();
    let phrase = words.join(" ");
    let letters = phrase.chars().filter(char::is_ascii_lowercase).count();
    if !phrase
        .chars()
        .all(|c| c.is_ascii_lowercase() || c == ' ' || c == '\'')
        || letters < 6
        || words.len() > 5
    {
        return err(format!(
            "voice.wake-word must be a phrase of at least 6 letters and at most 5 words, \
             using only a-z (got {s:?})"
        ));
    }
    Ok(phrase)
}

fn parse_sites(v: &Value) -> Result<Vec<Site>, ConfigError> {
    let mut sites = match v {
        // sites='[{"id":"ha","name":..,"url":..}, ...]' - array order wins.
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let obj = item
                    .as_object()
                    .ok_or_else(|| ConfigError(format!("sites[{i}] must be an object")))?;
                let id = match obj.get("id") {
                    Some(id) => as_string(id, &format!("sites[{i}].id"))?,
                    None => return err(format!("sites[{i}] is missing \"id\"")),
                };
                parse_site(&id, obj).map(|s| (i as f64, s))
            })
            .collect::<Result<Vec<_>, _>>()?,
        // sites.<id>.name=... - ordered by optional `order`, then id.
        Value::Object(map) => map
            .iter()
            .map(|(id, item)| {
                let obj = item.as_object().ok_or_else(|| {
                    ConfigError(format!(
                        "sites.{id} must have fields (e.g. sites.{id}.url=...)"
                    ))
                })?;
                let order = match obj.get("order") {
                    Some(o) => as_f64(o, &format!("sites.{id}.order"))?,
                    None => f64::MAX,
                };
                parse_site(id, obj).map(|s| (order, s))
            })
            .collect::<Result<Vec<_>, _>>()?,
        Value::Null => Vec::new(),
        _ => return err("sites must be a JSON array or set per site as sites.<id>.<field>"),
    };

    sites.sort_by(|(a, sa), (b, sb)| a.total_cmp(b).then_with(|| sa.id.cmp(&sb.id)));
    let sites: Vec<Site> = sites.into_iter().map(|(_, s)| s).collect();

    for (i, s) in sites.iter().enumerate() {
        if sites[..i].iter().any(|o| o.id == s.id) {
            return err(format!("site id {:?} is used more than once", s.id));
        }
    }
    Ok(sites)
}

fn parse_site(id: &str, obj: &Map<String, Value>) -> Result<Site, ConfigError> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || id.starts_with('-')
    {
        return err(format!(
            "site id {id:?} must use only lowercase letters, digits and '-' (snap config key rules)"
        ));
    }
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "id" | "name" | "url" | "icon" | "zoom" | "order"
        ) {
            return err(format!(
                "sites.{id}: unknown field {key:?} (expected name, url, icon, zoom, order)"
            ));
        }
    }
    let url = match obj.get("url") {
        Some(u) => as_string(u, &format!("sites.{id}.url"))?,
        None => {
            return err(format!(
                "sites.{id} is missing a url (snap set kitchen-shell sites.{id}.url=http://...)"
            ))
        }
    };
    validate_url(&format!("sites.{id}.url"), &url)?;
    let name = match obj.get("name") {
        Some(n) => as_string(n, &format!("sites.{id}.name"))?,
        None => id.to_string(),
    };
    let icon = match obj.get("icon") {
        Some(i) => Some(as_string(i, &format!("sites.{id}.icon"))?).filter(|s| !s.is_empty()),
        None => None,
    };
    let zoom = match obj.get("zoom") {
        Some(z) => Some(parse_zoom(z, &format!("sites.{id}.zoom"))?),
        None => None,
    };
    Ok(Site {
        id: id.to_string(),
        name,
        url,
        icon,
        zoom,
    })
}

fn validate_url(key: &str, url: &str) -> Result<(), ConfigError> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    match rest {
        Some(r)
            if !r.is_empty() && !r.starts_with('/') && !url.chars().any(char::is_whitespace) =>
        {
            Ok(())
        }
        _ => err(format!(
            "{key} must be an http:// or https:// URL with a host (got {url:?})"
        )),
    }
}

fn parse_zoom(v: &Value, key: &str) -> Result<f64, ConfigError> {
    let z = as_f64(v, key)?;
    if !(0.25..=5.0).contains(&z) {
        return err(format!("{key} must be between 0.25 and 5.0 (got {z})"));
    }
    Ok(z)
}

// snap set stores `x=5` as a JSON number but `x="5"` as a string, and
// people type both; accept either for numbers and booleans.

fn as_string(v: &Value, key: &str) -> Result<String, ConfigError> {
    match v {
        Value::String(s) => Ok(s.trim().to_string()),
        Value::Number(n) => Ok(n.to_string()),
        _ => err(format!("{key} must be a string")),
    }
}

fn as_f64(v: &Value, key: &str) -> Result<f64, ConfigError> {
    match v {
        Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| ConfigError(format!("{key} is not a number"))),
        Value::String(s) => s
            .trim()
            .parse()
            .map_err(|_| ConfigError(format!("{key} must be a number (got {s:?})"))),
        _ => err(format!("{key} must be a number")),
    }
}

fn as_bool(v: &Value, key: &str) -> Result<bool, ConfigError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) => match s.trim() {
            "true" | "yes" | "on" | "1" => Ok(true),
            "false" | "no" | "off" | "0" | "" => Ok(false),
            _ => err(format!("{key} must be true or false (got {s:?})")),
        },
        _ => err(format!("{key} must be true or false")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(v: Value) -> Result<Config, ConfigError> {
        from_snap_config(v.as_object().unwrap())
    }

    #[test]
    fn empty_config_is_valid() {
        assert_eq!(cfg(json!({})).unwrap(), Config::default());
    }

    #[test]
    fn map_form_orders_by_order_then_id() {
        let c = cfg(json!({"sites": {
            "recipes": {"name": "Recipes", "url": "http://mealie.lan:9000", "order": 2},
            "ha": {"name": "Home", "url": "https://ha.lan:8123", "order": "1"},
            "grocy": {"url": "http://grocy.lan"}
        }}))
        .unwrap();
        let ids: Vec<_> = c.sites.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["ha", "recipes", "grocy"]);
        assert_eq!(c.sites[2].name, "grocy");
    }

    #[test]
    fn array_form_keeps_order() {
        let c = cfg(json!({"sites": [
            {"id": "b", "name": "B", "url": "http://b.lan", "icon": "🍲", "zoom": 1.25},
            {"id": "a", "name": "A", "url": "http://a.lan"}
        ]}))
        .unwrap();
        assert_eq!(c.sites[0].id, "b");
        assert_eq!(c.sites[0].icon.as_deref(), Some("🍲"));
        assert_eq!(c.zoom_for(&c.sites[0]), 1.25);
        assert_eq!(c.zoom_for(&c.sites[1]), 1.0);
    }

    #[test]
    fn rejects_bad_urls() {
        for url in [
            "ftp://x",
            "homeassistant.lan",
            "http://",
            "http:///path",
            "http://a b",
        ] {
            assert!(cfg(json!({"sites": {"x": {"url": url}}})).is_err(), "{url}");
        }
    }

    #[test]
    fn rejects_missing_url_and_unknown_fields() {
        assert!(cfg(json!({"sites": {"x": {"name": "X"}}})).is_err());
        assert!(cfg(json!({"sites": {"x": {"url": "http://x", "colour": "red"}}})).is_err());
        assert!(cfg(json!({"sites": {"x": "http://x"}})).is_err());
    }

    #[test]
    fn rejects_duplicate_ids_in_array() {
        assert!(cfg(json!({"sites": [
            {"id": "a", "url": "http://a"}, {"id": "a", "url": "http://b"}
        ]}))
        .is_err());
    }

    #[test]
    fn default_site_must_exist() {
        assert!(cfg(json!({"default-site": "ha"})).is_err());
        let c = cfg(json!({"default-site": "ha", "sites": {"ha": {"url": "http://ha"}}})).unwrap();
        assert_eq!(c.default_site.as_deref(), Some("ha"));
        let c = cfg(json!({"default-site": ""})).unwrap();
        assert_eq!(c.default_site, None);
    }

    #[test]
    fn scalar_options_accept_strings_and_numbers() {
        let c = cfg(json!({
            "idle-timeout": "5", "ignore-tls-errors": "true", "zoom": 1.5,
            "theme": "light", "clock-format": "12h"
        }))
        .unwrap();
        assert_eq!(c.idle_timeout, 5);
        assert!(c.ignore_tls_errors);
        assert_eq!(c.zoom, 1.5);
        assert_eq!(c.theme, Theme::Light);
        assert_eq!(c.clock_format, ClockFormat::H12);
        assert!(cfg(json!({"idle-timeout": -1})).is_err());
        assert!(cfg(json!({"idle-timeout": 2.5})).is_err());
        assert!(cfg(json!({"zoom": 9})).is_err());
        assert!(cfg(json!({"theme": "neon"})).is_err());
    }

    #[test]
    fn voice_is_off_until_asked_for() {
        let c = cfg(json!({})).unwrap();
        assert!(!c.voice.enabled);
        assert_eq!(c.voice.wake_word, "demeter");
        assert_eq!(c.shopping_list.url, None);
    }

    #[test]
    fn voice_options() {
        let c = cfg(json!({
            "voice": {"enabled": "true", "wake-word": " Okay  Kitchen ",
                      "wake-sensitivity": "high", "input-device": "plughw:CARD=ArrayUAC10",
                      "input-volume": 80, "output-device": "", "spoken-replies": false},
            "shopping-list": {"url": "https://list.tail1234.ts.net/"}
        }))
        .unwrap();
        assert!(c.voice.enabled);
        assert_eq!(c.voice.wake_word, "okay kitchen");
        assert_eq!(c.voice.wake_sensitivity, Sensitivity::High);
        assert_eq!(c.voice.input_device, "plughw:CARD=ArrayUAC10");
        assert_eq!(c.voice.output_device, "auto");
        assert_eq!(c.voice.input_volume, Some(80));
        assert!(!c.voice.spoken_replies);
        assert_eq!(
            c.shopping_list.url.as_deref(),
            Some("https://list.tail1234.ts.net")
        );
    }

    #[test]
    fn rejects_bad_voice_options() {
        for v in [
            json!({"voice": {"wake-word": "hey"}}),
            json!({"voice": {"wake-word": "hé kitchen"}}),
            json!({"voice": {"wake-word": "computer 5000"}}),
            json!({"voice": {"wake-sensitivity": "max"}}),
            json!({"voice": {"input-volume": 101}}),
            json!({"voice": {"input-volume": "loud"}}),
            json!({"voice": {"volume": 3}}),
            json!({"voice": true}),
            json!({"shopping-list": {"url": "list.lan:8100"}}),
            json!({"shopping-list": {"token": "x"}}),
        ] {
            assert!(cfg(v.clone()).is_err(), "{v}");
        }
    }

    #[test]
    fn reads_a_config_written_before_voice_existed() {
        let mut old = serde_json::to_value(Config::default()).unwrap();
        old.as_object_mut().unwrap().remove("voice");
        old.as_object_mut().unwrap().remove("shopping-list");
        assert_eq!(
            serde_json::from_value::<Config>(old).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn merges_snapctl_stream() {
        let m = merge_documents("{\"zoom\": 1.2}\n{\"sites\": {\"a\": {\"url\": \"http://a\"}}}\n")
            .unwrap();
        let c = from_snap_config(&m).unwrap();
        assert_eq!(c.zoom, 1.2);
        assert_eq!(c.sites.len(), 1);
        assert!(merge_documents("[1]").is_err());
        assert!(merge_documents("").unwrap().is_empty());
    }

    #[test]
    fn normalized_output_round_trips() {
        let c = cfg(json!({"default-site": "a", "sites": {"a": {"url": "http://a", "name": "A"}}}))
            .unwrap();
        let s = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&s).unwrap();
        assert_eq!(c, back);
    }
}
