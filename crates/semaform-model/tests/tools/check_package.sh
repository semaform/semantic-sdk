#!/bin/sh
# Packages the crate, then builds and tests the package outside this repository.
# Arguments, such as --allow-dirty, are passed to `cargo package`.
set -eu

cd "$(dirname "$0")/../../../.."
cargo package -p semaform-model --locked "$@"

version=$(cargo pkgid -p semaform-model | sed 's/.*[#@]//')
name="semaform-model-$version"
target=$(cargo metadata --format-version 1 --no-deps --locked |
    sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
tar -xzf "$target/package/$name.crate" -C "$folder"
cd "$folder/$name"

fixtures=tests/fixtures/ossie-f04ba81
for file in LICENSE NOTICE PROVENANCE.md ossie-schema.json; do
    test -f "$fixtures/$file" || { echo "missing $fixtures/$file" >&2; exit 1; }
done
examples=$(find "$fixtures/examples" -type f | wc -l)
test "$examples" -eq 8 || { echo "expected 8 examples, found $examples" >&2; exit 1; }

CARGO_TARGET_DIR="$folder/target" cargo test --locked
echo "$name builds and passes its tests on its own"
