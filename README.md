# Local Assistant

An offline AI assistant for Android and iOS. A small open-source model runs on
the phone, and nothing you type leaves it. "Local Assistant" is a placeholder name.

All app code is Rust: a [Tauri 2](https://tauri.app) shell, a
[Leptos](https://leptos.dev) UI compiled to WebAssembly, and a core that runs
models with [llama.cpp](https://github.com/ggml-org/llama.cpp).

## Layout

| Crate | What it does |
| --- | --- |
| `core-download` | Downloads one file: resume, retry, hash check |
| `core-engine` | The `LlmEngine` trait, and llama.cpp behind it |
| `core-models` | Model catalog, license rules, memory limits |
| `core-store` | SQLite: conversations, settings, installed models, downloads |
| `core-skills` | Built-in tools, and the prompt an agent gives the model |
| `core-export` | Chats as Markdown, PDF or Excel files |
| `platform` | What only the phone's system can do: background downloads, memory facts, share sheet |
| `api` | Types shared by the app and the UI |
| `app` | Tauri commands and events |
| `ui` | Screens |

`catalog/catalog.json` lists the models, each pinned to a repository, commit and
SHA-256 on Hugging Face.

## Build and run

You need Rust, [Trunk](https://trunkrs.dev) 0.22, the Tauri CLI 2.13, and
[Tauri's system packages](https://tauri.app/start/prerequisites/).

```sh
cd crates/app
tauri dev --features testing
```

The app downloads models from Hugging Face. On phones the system fetches the file, so
it goes on while the app is closed. Android's service can only fetch a whole file, so
after a pause the app itself fetches the rest, and has to stay open for that. On a
computer the app always does it itself. Unfinished files end in `.part`.

The `testing` feature is for development. Never ship a build with it on. It:

- picks up files named after a catalog entry, such as `qwen3-0.6b-q4km.gguf`, from
  the app's `models` folder, without checking them. On Linux that is
  `~/.local/share/dev.localassistant.mobile/models/`, and on Android
  `/sdcard/Android/data/dev.localassistant.mobile/files/models/`.
- saves exported files to the folder in `FILES`, if it is set, instead of asking where.
- reads `HF_ENDPOINT` and `CATALOG`, to download from another server or use another
  model list.

For Android, install the SDK (platform 37) and NDK 27, set `ANDROID_HOME`, `NDK_HOME`
and `ANDROID_NDK`, then run
`tauri android build --apk --debug --target aarch64 --features testing`.

After changing dependencies, run `crates/ui/licenses/make.sh` to renew the license list
in the app.

## Test

```sh
cargo test --workspace
TEST_MODEL=/path/to/qwen3-0.6b.gguf cargo test -p core-engine   # also runs a real model
```

The tests need no phone, window or network. Those of `app` run the whole core against a stand-in model and a
stand-in Hugging Face server (`crates/app/src/testing.rs`). Those of `ui` run the logic behind the screens
against a stand-in core (`crates/ui/src/testing.rs`). Not covered are how the screens look, and the few lines
in `platform` that call Android and iOS.
