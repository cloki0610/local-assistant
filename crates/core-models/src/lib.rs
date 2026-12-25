//! The model catalog and the rules for what may be offered on a given phone.

mod hub;

use serde::{Deserialize, Serialize};

pub use hub::{FoundFile, FoundRepo, files, search};

const BUNDLED: &str = include_str!("../../../catalog/catalog.json");

const LICENSES: &[&str] = &["apache-2.0", "mit"];
/// Standard quants only. Candle can't read the IQ formats, and we may move to it.
const QUANTS: &[&str] = &["Q4_0", "Q4_K_M", "Q5_K_M", "Q6_K", "Q8_0"];

const RECOMMENDED_SHARE: f64 = 0.30;
const OK_SHARE: f64 = 0.40;

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("catalog is not valid JSON: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("{id}: {reason}")]
    Rule { id: String, reason: String },
}

#[derive(Clone, Debug, Deserialize)]
pub struct Catalog {
    pub version: u32,
    pub models: Vec<Model>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub size_bytes: u64,
    pub license: String,
    pub base_model: String,
    pub quant: String,
    pub min_ram_gb: u32,
    #[serde(default)]
    pub tool_calling: ToolCalling,
    /// Where to download the file. Absent until the exact file has been checked and pinned.
    pub source: Option<Source>,
    /// Found on Hugging Face by the user, rather than on our list.
    #[serde(default)]
    pub found: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCalling {
    Native,
    /// One simple call at a time.
    Basic,
    /// Can't, or hasn't been tried yet.
    #[default]
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub repo: String,
    pub revision: String,
    pub file: String,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Recommended,
    Ok,
    TooLarge,
}

impl Catalog {
    /// Sets the models the user found. Ones that break a rule, or are on the list already, are left out.
    pub fn with_found(mut self, models: impl IntoIterator<Item = Model>) -> Self {
        self.models.retain(|m| !m.found);
        for m in models {
            if self.get(&m.id).is_none() && check(&m).is_ok() {
                self.models.push(m);
            }
        }
        self
    }

    pub fn bundled() -> Result<Self, CatalogError> {
        Self::parse(BUNDLED)
    }

    /// Parses a catalog and rejects the whole file if any entry breaks a rule.
    pub fn parse(json: &str) -> Result<Self, CatalogError> {
        let catalog: Self = serde_json::from_str(json)?;
        for (i, m) in catalog.models.iter().enumerate() {
            let rule = |reason| CatalogError::Rule { id: m.id.clone(), reason };
            check(m).map_err(rule)?;
            if catalog.models[..i].iter().any(|other| other.id == m.id) {
                return Err(rule("duplicate id".into()));
            }
        }
        Ok(catalog)
    }

    pub fn get(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|m| m.id == id)
    }
}

/// The rules every model must follow, wherever it was found.
fn check(m: &Model) -> Result<(), String> {
    // The id becomes a file name.
    if m.id.is_empty() || !m.id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
        return Err("id may only contain letters, digits, '-', '_' and '.'".into());
    }
    if !LICENSES.contains(&m.license.as_str()) {
        return Err(format!("license '{}' is not allowed", m.license));
    }
    if !QUANTS.contains(&m.quant.as_str()) {
        return Err(format!("quant '{}' is not allowed", m.quant));
    }
    if let Some(s) = &m.source {
        if !is_hex(&s.revision, 40) {
            return Err("revision must be a full commit hash, not a branch".into());
        }
        if !is_hex(&s.sha256, 64) {
            return Err("sha256 must be 64 hex digits".into());
        }
    }
    Ok(())
}

/// Whether a reply from Hugging Face's model API allows a download: an open
/// license, and no sign-up wall. `None` if the reply can't be read.
pub fn allows_download(api_reply: &str) -> Option<bool> {
    let reply: hub::Reply = serde_json::from_str(api_reply).ok()?;
    Some(reply.open_license().is_some())
}

/// How well a model file of this size suits a phone with this much memory.
pub fn fit(size_bytes: u64, ram_bytes: u64) -> Fit {
    match ram_share(size_bytes, ram_bytes) {
        s if s <= RECOMMENDED_SHARE => Fit::Recommended,
        s if s <= OK_SHARE => Fit::Ok,
        _ => Fit::TooLarge,
    }
}

/// The memory size a phone is sold with. The system keeps some for itself, so
/// a 4 GB phone reports about 3.7 GB, and the limits are defined on the 4.
pub fn advertised_ram(reported_bytes: u64) -> u64 {
    reported_bytes.div_ceil(1 << 30) * 1_000_000_000
}

pub fn ram_share(size_bytes: u64, ram_bytes: u64) -> f64 {
    size_bytes as f64 / ram_bytes.max(1) as f64
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    fn with(field: &str, value: &str) -> String {
        let mut m = serde_json::json!({
            "id": "a", "name": "A", "description": "", "size_bytes": 1, "license": "mit",
            "base_model": "x/y", "quant": "Q4_K_M", "min_ram_gb": 4,
            "source": { "repo": "x/y", "revision": "a".repeat(40), "file": "a.gguf", "sha256": "b".repeat(64) }
        });
        match field.strip_prefix("source.") {
            Some(f) => m["source"][f] = value.into(),
            None => m[field] = value.into(),
        }
        serde_json::json!({ "version": 1, "models": [m] }).to_string()
    }

    #[test]
    fn bundled_catalog_is_valid_and_has_the_planned_models() {
        let c = Catalog::bundled().unwrap();
        assert_eq!(c.models.len(), 7);
        assert!(c.models.iter().all(|m| m.source.is_some()), "every model must be pinned");
        assert_eq!(fit(c.get("qwen3-1.7b-q4km").unwrap().size_bytes, 4 * GB), Fit::Recommended);
        assert!(c.get("qwen3-1.7b-q4km").is_some());
    }

    #[test]
    fn a_valid_entry_parses() {
        assert!(Catalog::parse(&with("name", "B")).is_ok());
    }

    #[test]
    fn rejects_entries_that_break_a_rule() {
        for (field, value) in [
            ("license", "llama3"),
            ("quant", "IQ4_XS"),
            ("id", "../escape"),
            ("id", ""),
            ("source.revision", "main"),
            ("source.sha256", "abc"),
        ] {
            let result = Catalog::parse(&with(field, value));
            assert!(matches!(result, Err(CatalogError::Rule { .. })), "{field}={value} was accepted");
        }
    }

    #[test]
    fn rejects_two_entries_with_one_id() {
        let mut list: serde_json::Value = serde_json::from_str(&with("name", "B")).unwrap();
        let copy = list["models"][0].clone();
        list["models"].as_array_mut().unwrap().push(copy);
        let error = Catalog::parse(&list.to_string()).unwrap_err().to_string();
        assert!(error.contains("duplicate"), "{error}");
    }

    #[test]
    fn live_check_needs_an_open_license_and_no_gate() {
        let check = |json: &str| allows_download(json);
        assert_eq!(check(r#"{"gated":false,"cardData":{"license":"mit"}}"#), Some(true));
        assert_eq!(check(r#"{"gated":"manual","cardData":{"license":"mit"}}"#), Some(false));
        assert_eq!(check(r#"{"gated":false,"cardData":{"license":"llama3"}}"#), Some(false));
        assert_eq!(check(r#"{"gated":false,"cardData":{}}"#), Some(false));
        assert_eq!(check(r#"{"gated":false}"#), Some(false));
        assert_eq!(check("<html>Sign in to Wi-Fi</html>"), None);
    }

    #[test]
    fn fit_limits_match_the_specification_on_a_4_gb_phone() {
        assert_eq!(fit(1_100_000_000, 4 * GB), Fit::Recommended);
        assert_eq!(fit(1_200_000_000, 4 * GB), Fit::Recommended);
        assert_eq!(fit(1_600_000_000, 4 * GB), Fit::Ok);
        assert_eq!(fit(1_900_000_000, 4 * GB), Fit::TooLarge);
    }

    #[test]
    fn advertised_ram_undoes_what_the_system_reserves() {
        assert_eq!(advertised_ram(3_700_000_000), 4 * GB);
        assert_eq!(advertised_ram(7_600_000_000), 8 * GB);
        assert_eq!(advertised_ram(4 << 30), 4 * GB);
    }

    #[test]
    fn unknown_memory_never_recommends_a_model() {
        assert_eq!(fit(GB, 0), Fit::TooLarge);
    }
}
