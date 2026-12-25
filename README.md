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
| `platform` | Memory and CPU facts from the operating system |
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

The app downloads models from Hugging Face. Downloads run only while the app is
open. Unfinished files end in `.part` and carry on where they stopped.

The `testing` feature is for development. Never ship a build with it on. It:

- picks up files named after a catalog entry, such as `qwen3-0.6b-q4km.gguf`, from
  the app's `models` folder, without checking them. On Linux that is
  `~/.local/share/dev.localassistant.mobile/models/`.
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
