use api::{Download, DownloadState};
use leptos::prelude::*;

use crate::app::Model;
use crate::icons::{self, Icon};

#[component]
pub fn DownloadScreen() -> impl IntoView {
    let model = expect_context::<Model>();
    let download = Memo::new(move |_| model.fetching.with(|id| model.download(id)));
    let name = move || {
        let id = model.fetching.get();
        model.catalog.with(|c| {
            c.iter().flat_map(|c| &c.models).find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_default()
        })
    };
    // Between tapping Download and the first report there is nothing yet.
    let state = move || download.with(|d| d.as_ref().map_or(DownloadState::Queued, |d| d.state));
    let done = move || download.with(|d| d.as_ref().map_or(0, percent));
    let working = move || {
        matches!(state(), DownloadState::Downloading | DownloadState::Verifying | DownloadState::Queued)
    };
    let halted = move || matches!(state(), DownloadState::Paused | DownloadState::Failed);
    let amount = move || {
        download.with(|d| {
            d.as_ref().map(|d| format!("{} MB of {} MB", megabytes(d.bytes_done), megabytes(d.bytes_total)))
        })
    };
    let speed = move || {
        download.with(|d| {
            d.as_ref()
                .filter(|d| d.bytes_per_sec >= 50_000.0)
                .map(|d| format!("{:.1} MB/s", d.bytes_per_sec / 1e6))
        })
    };
    let note = move || match state() {
        DownloadState::Queued if model.downloads.with(|list| list.iter().any(|d| is_busy(d.state))) => {
            "Next, after the current download".to_owned()
        }
        DownloadState::Queued => "Starting".to_owned(),
        DownloadState::Downloading => download.with(|d| d.as_ref().map(time_left).unwrap_or_default()),
        DownloadState::Waiting if model.settings.with(|s| s.as_ref().is_some_and(|s| s.wifi_only)) => {
            "Waiting for Wi-Fi. It will carry on by itself.".to_owned()
        }
        DownloadState::Waiting => "No connection. It will carry on by itself.".to_owned(),
        DownloadState::Verifying => "Checking the file is intact".to_owned(),
        DownloadState::Paused => "Paused. It will carry on from here.".to_owned(),
        DownloadState::Failed => download
            .with(|d| d.as_ref().and_then(|d| d.error.clone()))
            .unwrap_or_else(|| "It didn’t work.".into()),
        DownloadState::Ready | DownloadState::Cancelled => String::new(),
    };
    let advice = move || {
        if halted() {
            "Nothing is lost while it’s paused."
        } else if download.with(|d| d.as_ref().is_some_and(|d| d.background)) {
            "You can lock your phone or leave the app. You’ll get a notification when it’s downloaded."
        } else {
            "Keep the app open while it downloads. If it’s interrupted, nothing is lost."
        }
    };
    let checking = move || state() == DownloadState::Verifying;
    view! {
        <main class="screen getting">
            <h1 class="centered">"Getting your model"</h1>
            <div>
                <p class="model">{name}</p>
                <p class="percent">{done} "%"</p>
            </div>
            <div class="progress" class:working=working role="progressbar" aria-label="Download progress"
                aria-valuemin="0" aria-valuemax="100" aria-valuenow=done>
                <i style=move || format!("width: {}%", done())></i>
            </div>
            <div>
                <p class="row">
                    <strong>{amount}</strong>
                    <span class="quiet">{speed}</span>
                </p>
                <p class="quiet" role="status">{note}</p>
            </div>
            <ol class="steps">
                <li class:now=move || !checking()>"Download"</li>
                <li class:now=checking>"Check the file is intact"</li>
                <li>
                    {move || {
                        if model.active_model().is_some() { "Ready to use" } else { "Load it and open your chat" }
                    }}
                </li>
            </ol>
            <p class="quiet push">{advice}</p>
            <div class="row">
                <Show
                    when=halted
                    fallback=move || {
                        view! {
                            <button class="plain" on:click=move |_| model.change_download("download_pause")>
                                <Icon path=icons::PAUSE size=18 />
                                "Pause"
                            </button>
                        }
                    }
                >
                    <button class="plain" on:click=move |_| model.change_download("download_resume")>
                        <Icon path=icons::PLAY size=18 />
                        {move || if state() == DownloadState::Failed { "Try again" } else { "Resume" }}
                    </button>
                </Show>
                <button class="plain danger" on:click=move |_| model.change_download("download_cancel")>
                    <Icon path=icons::CLOSE size=18 />
                    "Cancel"
                </button>
            </div>
            <button class="primary large" on:click=move |_| model.home()>
                "Browse the app"
            </button>
        </main>
    }
}

/// Whether the one download that runs at a time is this one.
fn is_busy(state: DownloadState) -> bool {
    matches!(state, DownloadState::Downloading | DownloadState::Waiting | DownloadState::Verifying)
}

/// Rounded down, so it only says 100 when every byte is here.
pub fn percent(d: &Download) -> u64 {
    d.bytes_done * 100 / d.bytes_total.max(1)
}

fn megabytes(bytes: u64) -> String {
    let mb = (bytes / 1_000_000).to_string();
    let split = mb.len().saturating_sub(3);
    if split == 0 { mb } else { format!("{},{}", &mb[..split], &mb[split..]) }
}

fn time_left(d: &Download) -> String {
    // It says nothing yet about how long it will take.
    if d.bytes_per_sec < 50_000.0 {
        return String::new();
    }
    let minutes = (d.bytes_total - d.bytes_done) as f64 / d.bytes_per_sec / 60.0;
    match minutes.round() as u64 {
        0 => "Less than a minute left".into(),
        1 => "About 1 minute left".into(),
        m if m < 120 => format!("About {m} minutes left"),
        m => format!("About {} hours left", m / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download(done: u64, speed: f64) -> Download {
        Download {
            model_id: String::new(),
            state: DownloadState::Downloading,
            bytes_done: done,
            bytes_total: 1_100_000_000,
            bytes_per_sec: speed,
            background: false,
            error: None,
        }
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(megabytes(506_000_000), "506");
        assert_eq!(megabytes(1_100_000_000), "1,100");
        assert_eq!(percent(&download(1_099_999_999, 0.0)), 99);
        assert_eq!(time_left(&download(506_000_000, 5.6e6)), "About 2 minutes left");
        assert_eq!(time_left(&download(1_099_000_000, 5.6e6)), "Less than a minute left");
        assert_eq!(time_left(&download(0, 1e5)), "About 3 hours left");
        assert_eq!(time_left(&download(0, 1000.0)), "", "too slow to tell");
    }
}
