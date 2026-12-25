//! Reads replies from Hugging Face's model API, and keeps only what the app may use.

use serde::Deserialize;
use serde_json::Value;

use crate::{LICENSES, Model, QUANTS, Source, ToolCalling, check};

/// At a quant this app takes, a file holds at least half a byte for each parameter.
const BYTES_PER_PARAMETER: f64 = 0.5;

#[derive(Deserialize)]
pub struct Reply {
    #[serde(default)]
    id: String,
    /// The commit the reply describes.
    #[serde(default)]
    sha: String,
    /// `false`, or the kind of approval needed.
    gated: Value,
    #[serde(rename = "cardData", default)]
    card: Option<Card>,
    /// What it is for, such as `text-generation`.
    #[serde(default)]
    pipeline_tag: Option<String>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    gguf: Option<Gguf>,
    #[serde(default)]
    siblings: Vec<File>,
}

#[derive(Deserialize)]
struct Card {
    #[serde(default)]
    license: Value,
    #[serde(default)]
    base_model: Value,
}

#[derive(Deserialize)]
struct Gguf {
    /// Number of parameters.
    #[serde(default)]
    total: u64,
}

#[derive(Deserialize)]
struct File {
    rfilename: String,
    lfs: Option<Lfs>,
}

#[derive(Deserialize)]
struct Lfs {
    sha256: String,
    size: u64,
}

impl Reply {
    /// The license, if it is one we allow and there is no sign-up wall.
    pub fn open_license(&self) -> Option<&'static str> {
        let license = self.card.as_ref()?.license.as_str()?;
        LICENSES.iter().copied().find(|l| *l == license && self.gated == false)
    }

    /// Whether it chats, rather than, say, turns speech into text. Many have no tag.
    fn chats(&self) -> bool {
        let kind = self.pipeline_tag.as_deref();
        matches!(kind, None | Some("text-generation" | "image-text-to-text" | "any-to-any"))
    }

    /// The model this one was made from. Some repositories list several, and the first is enough
    /// because they are versions of the same one.
    fn base_model(&self) -> Option<&str> {
        let base = &self.card.as_ref()?.base_model;
        base.as_str().or_else(|| base.get(0)?.as_str())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FoundRepo {
    pub id: String,
    pub license: String,
    pub downloads: u64,
}

/// A file the app could download, and the catalog entry it would get.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundFile {
    pub file: String,
    pub model: Model,
}

/// Repositories in a search reply that hold a usable model of at most `max_bytes`.
/// `None` if the reply can't be read.
pub fn search(reply: &str, max_bytes: u64) -> Option<Vec<FoundRepo>> {
    let repos: Vec<Reply> = serde_json::from_str(reply).ok()?;
    let small = |r: &Reply| {
        let parameters = r.gguf.as_ref().map_or(0, |g| g.total);
        parameters as f64 * BYTES_PER_PARAMETER <= max_bytes as f64
    };
    Some(
        repos
            .iter()
            .filter(|r| small(r) && r.chats())
            .filter_map(|r| {
                let license = r.open_license()?.to_owned();
                Some(FoundRepo { id: r.id.clone(), license, downloads: r.downloads })
            })
            .collect(),
    )
}

/// The files in one repository that the app can use, smallest first.
/// `None` if the reply can't be read or the license isn't open.
pub fn files(reply: &str) -> Option<Vec<FoundFile>> {
    let repo: Reply = serde_json::from_str(reply).ok()?;
    let license = repo.open_license()?;
    let base_model = repo.base_model().unwrap_or(&repo.id).to_owned();
    let name = repo.id.rsplit('/').next()?;
    let name = name.trim_end_matches("-GGUF").trim_end_matches("-gguf").replace('-', " ");
    let mut found = repo
        .siblings
        .iter()
        .filter_map(|f| {
            let lower = f.rfilename.to_ascii_lowercase();
            let stem = lower.strip_suffix(".gguf")?;
            // Parts of a split model, and add-ons that only read images.
            if stem.contains("-of-") || stem.contains("mmproj") {
                return None;
            }
            let quant = QUANTS.iter().find(|q| stem.ends_with(&q.to_ascii_lowercase()))?;
            // IQ4_0 or UD-Q4_K_M would match too, but only the first is another format.
            let before = &stem[..stem.len() - quant.len()];
            if before.ends_with(|c: char| c.is_ascii_alphanumeric()) {
                return None;
            }
            let lfs = f.lfs.as_ref()?;
            let id = format!("hf-{}-{}", repo.id, f.rfilename.rsplit('/').next()?);
            let model = Model {
                id: id
                    .trim_end_matches(".gguf")
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' })
                    .collect(),
                name: name.clone(),
                description: format!("{} from {}", quant, repo.id),
                size_bytes: lfs.size,
                license: license.to_owned(),
                base_model: base_model.clone(),
                quant: (*quant).to_owned(),
                // The largest share of memory a model may fill is 40%.
                min_ram_gb: (lfs.size as f64 / 1e9 / 0.4).ceil() as u32,
                tool_calling: ToolCalling::None,
                source: Some(Source {
                    repo: repo.id.clone(),
                    revision: repo.sha.clone(),
                    file: f.rfilename.clone(),
                    sha256: lfs.sha256.clone(),
                }),
                found: true,
            };
            check(&model).ok()?;
            Some(FoundFile { file: f.rfilename.clone(), model })
        })
        .collect::<Vec<_>>();
    found.sort_by_key(|f| f.model.size_bytes);
    Some(found)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn repo(id: &str, license: &str, gated: Value, parameters: u64) -> Value {
        json!({ "id": id, "gated": gated, "cardData": { "license": license }, "downloads": 5,
                "gguf": { "total": parameters } })
    }

    #[test]
    fn search_keeps_only_open_models_that_fit() {
        let mut speech = repo("a/speech", "mit", json!(false), 1_000_000);
        speech["pipeline_tag"] = "automatic-speech-recognition".into();
        let reply = json!([
            repo("a/ok", "apache-2.0", json!(false), 1_700_000_000),
            repo("a/closed", "llama3.2", json!(false), 1_000_000),
            repo("a/gated", "mit", json!("auto"), 1_000_000),
            repo("a/huge", "mit", json!(false), 27_000_000_000),
            json!({ "id": "a/no-card", "gated": false }),
            speech,
        ]);
        let found = search(&reply.to_string(), 3_000_000_000).unwrap();
        assert_eq!(found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a/ok"]);
        assert_eq!(search("<html>", 1), None);
    }

    #[test]
    fn files_are_pinned_and_other_formats_left_out() {
        let file = |name: &str, size: u64| json!({ "rfilename": name, "lfs": { "sha256": "b".repeat(64), "size": size } });
        let mut reply = repo("maker/Tiny-1B-GGUF", "mit", json!(false), 1);
        reply["sha"] = "a".repeat(40).into();
        reply["cardData"]["base_model"] = json!(["base/Tiny-1B"]);
        reply["siblings"] = json!([
            file("Tiny-1B-Q8_0.gguf", 1_100),
            file("Tiny-1B-Q4_K_M.gguf", 600),
            file("Tiny-1B-UD-Q4_K_M.gguf", 650),
            file("Tiny-1B-IQ4_XS.gguf", 500),
            file("Tiny-1B-IQ4_0.gguf", 500),
            file("Tiny-1B-Q2_K.gguf", 400),
            file("mmproj-Tiny-Q8_0.gguf", 10),
            file("Tiny-1B-Q8_0-00001-of-00002.gguf", 10),
            json!({ "rfilename": "README.md" }),
        ]);
        let found = files(&reply.to_string()).unwrap();
        let names = found.iter().map(|f| f.file.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["Tiny-1B-Q4_K_M.gguf", "Tiny-1B-UD-Q4_K_M.gguf", "Tiny-1B-Q8_0.gguf"]);
        let model = &found[0].model;
        assert_eq!(model.id, "hf-maker-Tiny-1B-GGUF-Tiny-1B-Q4_K_M");
        assert_eq!((model.name.as_str(), model.base_model.as_str()), ("Tiny 1B", "base/Tiny-1B"));

        reply["cardData"]["license"] = "other".into();
        assert_eq!(files(&reply.to_string()), None);
    }
}
