use api::{AppError, MAX_TEMPERATURE, Settings, Theme};
use core_store::Store;

use crate::state::{AppState, store_error};

const TOKENS: std::ops::RangeInclusive<u32> = 64..=2048;

pub fn get(state: &AppState) -> Result<Settings, AppError> {
    read(&state.store()).map_err(store_error)
}

pub fn set(state: &AppState, new: &Settings) -> Result<(), AppError> {
    write(&state.store(), new).map_err(store_error)
}

/// Anything missing or unreadable gets its default.
fn read(store: &Store) -> core_store::Result<Settings> {
    let number =
        |key: &str| Ok::<_, core_store::StoreError>(store.setting(key)?.and_then(|v| v.parse().ok()));
    Ok(Settings {
        system_prompt: store.setting("system_prompt")?.unwrap_or_default(),
        temperature: number("temperature")?.unwrap_or(0.7_f32).clamp(0.0, MAX_TEMPERATURE),
        max_tokens: (number("max_tokens")?.unwrap_or(1024.0) as u32).clamp(*TOKENS.start(), *TOKENS.end()),
        wifi_only: store.setting("wifi_only")?.as_deref() != Some("false"),
        theme: match store.setting("theme")?.as_deref() {
            Some("light") => Theme::Light,
            Some("dark") => Theme::Dark,
            _ => Theme::System,
        },
    })
}

fn write(store: &Store, new: &Settings) -> core_store::Result<()> {
    let theme = match new.theme {
        Theme::System => "system",
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    store.set_setting("system_prompt", &new.system_prompt)?;
    store.set_setting("temperature", &new.temperature.to_string())?;
    store.set_setting("max_tokens", &new.max_tokens.to_string())?;
    store.set_setting("wifi_only", &new.wifi_only.to_string())?;
    store.set_setting("theme", theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_start_with_the_defaults_and_keep_changes() {
        let store = Store::open_in_memory().unwrap();
        let first = read(&store).unwrap();
        assert_eq!((first.temperature, first.max_tokens, first.wifi_only), (0.7, 1024, true));
        let changed = Settings {
            system_prompt: "Be brief.".into(),
            temperature: 1.2,
            max_tokens: 512,
            wifi_only: false,
            theme: Theme::Dark,
        };
        write(&store, &changed).unwrap();
        assert_eq!(read(&store).unwrap(), changed);
        store.set_setting("temperature", "99").unwrap();
        store.set_setting("max_tokens", "x").unwrap();
        let odd = read(&store).unwrap();
        assert_eq!((odd.temperature, odd.max_tokens), (1.5, 1024));
    }
}
