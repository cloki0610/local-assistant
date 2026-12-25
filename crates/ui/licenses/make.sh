#!/bin/sh
# Writes licenses.txt, which the app shows under About. Run it after dependencies change.
# Needs `cargo install cargo-about --features cli` and the dependencies' source (`cargo fetch`).
set -eu
cd "$(dirname "$0")"
llama=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/llama-cpp-sys-2-*/llama.cpp | tail -1)
line='----------------------------------------'
{
    printf 'llama.cpp and ggml\n\n'
    cat "$llama/LICENSE"
    printf '\n%s\n\nLucide icons\n\n' "$line"
    cat lucide.txt
    printf '\n%s\n\nAtkinson Hyperlegible Next and Mono\n\n' "$line"
    cat ../fonts/OFL.txt
    printf '\n%s\n\nNoto Sans and Noto Sans Mono\n\n' "$line"
    cat ../../core-export/fonts/OFL.txt
    printf '\n%s\n\n' "$line"
    cargo about generate --workspace --manifest-path ../../../Cargo.toml -c about.toml about.hbs
} > licenses.txt
