# Local Assistant

An offline AI assistant for Android and iOS. A small open-source model runs on
the phone, and nothing you type leaves it. "Local Assistant" is a placeholder name.

All app code is Rust: a [Tauri 2](https://tauri.app) shell, a
[Leptos](https://leptos.dev) UI compiled to WebAssembly, and a core that runs
models with [llama.cpp](https://github.com/ggml-org/llama.cpp).

## Layout

| Crate | What it does |
| --- | --- |
| `core-engine` | The `LlmEngine` trait, and llama.cpp behind it |
| `core-models` | Model catalog, license rules, memory limits |
| `core-store` | SQLite: conversations, settings, installed models |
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
tauri dev --features sideload
```

There is no downloader yet, so put a model in place by hand. With the `sideload`
feature the app picks up any file named after a catalog entry, for example
`qwen3-0.6b-q4km.gguf`, from its `models` folder:

- Linux: `~/.local/share/dev.localassistant.mobile/models/`
- macOS: `~/Library/Application Support/dev.localassistant.mobile/models/`
- Android, with a debug build installed and opened once:

  ```sh
  adb push qwen3-0.6b-q4km.gguf /data/local/tmp/
  adb shell run-as dev.localassistant.mobile cp /data/local/tmp/qwen3-0.6b-q4km.gguf models/
  ```

`sideload` skips the hash check. Don't ship a build with it on.

For Android, install the SDK (platform 37) and NDK 27, set `ANDROID_HOME`, `NDK_HOME`
and `ANDROID_NDK`, then run
`tauri android build --apk --debug --target aarch64 --features sideload`.

## Test

```sh
cargo test --workspace
TEST_MODEL=/path/to/qwen3-0.6b.gguf cargo test -p core-engine   # also runs a real model
```
