#!/usr/bin/env bash
set -euo pipefail

if [[ -z ${1:-} || $1 != *.sha256 ]]; then
    echo 'Uso: scripts/verify-alpha.sh <pacote.sha256>' >&2
    exit 1
fi
checksum=$(realpath -- "$1")
name=$(basename -- "$checksum" .sha256)
source_name=${name%-linux-*}-source
directory=$(dirname -- "$checksum")
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

(
    cd -- "$directory"
    sha256sum --check --strict "$(basename -- "$checksum")"
)
tar -xzf "$directory/$name.tar.gz" -C "$stage"
tar -xzf "$directory/$source_name.tar.gz" -C "$stage"

binary=$stage/$name/apollo
version=${source_name#apollo-rust-}
version=${version%-source}
[[ $("$binary" --version) == "Apollo Rust $version" ]]
[[ $("$binary" text "$stage/$name/fixtures/primeira-pagina.html") ==    $'Apollo Rust\nUma página local & aberta.\nO HTML passa por três etapas.' ]]
(
    cd -- "$stage/$source_name"
    CARGO_HOME="$stage/cargo" cargo test --offline --locked --workspace --all-features
)
