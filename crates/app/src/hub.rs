//! Looks things up online: other models on Hugging Face, and a newer model list.

use api::{AppError, EVENT_CATALOG, ErrorCode, Fit, Repo, RepoFile};
use core_download::Client;
use core_models::Catalog;
use tauri::{AppHandle, Emitter, Manager};

use crate::downloads::{self, hugging_face};
use crate::state::{AppState, CATALOG_FILE, store_error};

/// The model list in this app's own repository.
const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/cloki0610/local-assistant/main/catalog/catalog.json";

pub fn search(words: &str) -> Result<Vec<Repo>, AppError> {
    let words = encode(words.trim());
    let url = format!(
        "{}/api/models?search={words}&filter=gguf&sort=downloads&direction=-1&limit=100\
         &expand[]=gated&expand[]=cardData&expand[]=downloads&expand[]=pipeline_tag&expand[]=gguf",
        hugging_face()
    );
    let reply = Client::default().text(&url).ok_or_else(offline)?;
    let ram = core_models::advertised_ram(platform::total_memory());
    // Above 40% of the memory every file would be too large.
    let found = core_models::search(&reply, ram * 2 / 5).ok_or_else(offline)?;
    Ok(found.into_iter().map(|r| Repo { id: r.id, license: r.license, downloads: r.downloads }).collect())
}

pub fn files(repo: &str) -> Result<Vec<RepoFile>, AppError> {
    let ram = core_models::advertised_ram(platform::total_memory());
    let list = found_files(repo)?.into_iter().map(|f| RepoFile {
        file: f.file,
        quant: f.model.quant,
        size_bytes: f.model.size_bytes,
        fit: fit(f.model.size_bytes, ram),
    });
    Ok(list.collect())
}

/// Adds a found model to the list and starts to download it. Returns its id.
pub fn download(app: &AppHandle, repo: &str, file: &str) -> Result<String, AppError> {
    let state = app.state::<AppState>();
    let model = found_files(repo)?
        .into_iter()
        .find(|f| f.file == file)
        .ok_or_else(|| AppError::new(ErrorCode::NoModel, "This model is no longer available."))?
        .model;
    let json = serde_json::to_string(&model).expect("plain data is always valid JSON");
    state.store().save_found_model(&model.id, &json).map_err(store_error)?;
    state.set_catalog((*state.catalog()).clone()).map_err(store_error)?;
    let _ = app.emit(EVENT_CATALOG, ());
    downloads::start(app, &model.id)?;
    Ok(model.id)
}

fn found_files(repo: &str) -> Result<Vec<core_models::FoundFile>, AppError> {
    let url = format!("{}/api/models/{}?blobs=true", hugging_face(), encode(repo).replace("%2F", "/"));
    let reply = Client::default().text(&url).ok_or_else(offline)?;
    core_models::files(&reply).ok_or_else(|| {
        AppError::new(ErrorCode::Internal, "This model can’t be downloaded because its license isn’t open.")
    })
}

/// Looks for a newer model list. Any problem is ignored: the old list still works.
pub fn refresh_catalog(app: &AppHandle) {
    if cfg!(feature = "testing") && std::env::var_os("CATALOG").is_some() {
        return;
    }
    let state = app.state::<AppState>();
    let Some(json) = Client::default().text(CATALOG_URL) else { return };
    let Ok(new) = Catalog::parse(&json) else { return };
    if new.version > state.catalog().version
        && std::fs::write(state.data_dir.join(CATALOG_FILE), json).is_ok()
        && state.set_catalog(new).is_ok()
    {
        let _ = app.emit(EVENT_CATALOG, ());
    }
}

pub fn fit(size_bytes: u64, ram_bytes: u64) -> Fit {
    match core_models::fit(size_bytes, ram_bytes) {
        core_models::Fit::Recommended => Fit::Recommended,
        core_models::Fit::Ok => Fit::Ok,
        core_models::Fit::TooLarge => Fit::TooLarge,
    }
}

fn offline() -> AppError {
    AppError::new(ErrorCode::Network, "Can’t reach Hugging Face. Check your connection and try again.")
}

/// Percent-encodes text for use in an address.
pub fn encode(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    text.bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn addresses_are_encoded() {
        assert_eq!(super::encode("qwen 3&x=é"), "qwen%203%26x%3D%C3%A9");
    }
}
