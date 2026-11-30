#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
output=${1:-dist}
mkdir -p -- "$output"
output=$(realpath -- "$output")
version=$(sed -n 's/^version = "\([0-9A-Za-z.-]*\)"$/\1/p' Cargo.toml)
kernel=$(uname -s)
architecture=$(uname -m)
if [[ $kernel != Linux || $architecture != x86_64 || -z $version ]]; then
    echo 'Este pacote alfa exige Linux x86_64.' >&2
    exit 1
fi

# shellcheck disable=SC1091
source /etc/os-release
distribution=${ID:?Distribuição sem identificador}
distribution_version=${VERSION_ID:-rolling}
base=apollo-rust-$version
binary=$base-linux-$architecture-$distribution-$distribution_version
source_package=$base-source
build_dir=${APOLLO_BUILD_DIR:-target}
epoch=${SOURCE_DATE_EPOCH:-0}
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

cargo build --locked --release -p apollo-cli --features desktop --target-dir "$build_dir"
mkdir -p -- "$stage/$binary" "$stage/$source_package/.cargo"
install -m 755 "$build_dir/release/apollo" "$stage/$binary/apollo"
cp README.md GDD.md LICENSE CONTRIBUTING.md SECURITY.md "$stage/$binary/"
cp -r docs fixtures "$stage/$binary/"
{
    printf '%s\n' "$binary"
    rustc --version
    cargo --version
    getconf GNU_LIBC_VERSION
    printf 'SDL2 %s\n' "$(pkg-config --modversion sdl2)"
    printf 'SDL2_ttf %s\n' "$(pkg-config --modversion SDL2_ttf)"
} > "$stage/$binary/BUILD.txt"

cp -r .github .dockerignore .gitignore Cargo.toml Cargo.lock GDD.md LICENSE README.md CONTRIBUTING.md SECURITY.md \
    cli docs engine filters fixtures packaging scripts "$stage/$source_package/"
(
    cd -- "$stage/$source_package"
    cargo vendor --locked --versioned-dirs vendor > .cargo/config.toml
    test -s .cargo/config.toml
)

archive() {
    tar -C "$stage" --sort=name --format=gnu --mtime="@$epoch" \
        --owner=0 --group=0 --numeric-owner --mode='u+rw,go+rX,go-w' -cf - "$1" | gzip -n > "$output/$1.tar.gz"
}
archive "$binary"
archive "$source_package"
(
    cd -- "$output"
    sha256sum "$binary.tar.gz" "$source_package.tar.gz" > "$binary.sha256"
    sha256sum --check "$binary.sha256"
)
