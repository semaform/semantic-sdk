#!/bin/sh
# Tests the scripts in this folder and what the packages say about themselves.
#
#   sh release/tests.sh [NAME...]
#
# Without names, it runs all tests.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
. "$here/lib.sh"

all=$(sed -n 's/^test_\([a-z0-9_]*\)() {$/\1/p' "$here/tests.sh")
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
trap 'exit 130' INT TERM

fail() {
    echo "$*" >&2
    exit 1
}

# Copies the files of the working tree that Git knows or would add.
copy_to() {
    mkdir -p "$1"
    (cd "$root" && git ls-files -co --exclude-standard | while IFS= read -r file; do
        if [ -f "$file" ]; then printf '%s\n' "$file"; fi
    done | tar -cf - -T -) | tar -xf - -C "$1"
}

# The packages of the workspace in the folder, as JSON.
packages_of() {
    (cd "$1" && cargo metadata --no-deps --locked --format-version 1) | jq -c '.packages[]'
}

test_main_forbids_publishing() {
    packages_of "$root" >"$mine/packages"
    test "$(wc -l <"$mine/packages")" -eq 5 || fail "expected 5 packages"
    open=$(jq -r 'select(.publish != []) | .name' "$mine/packages")
    test -z "$open" || fail "these can be published: $open"
}

test_scaffolds_forbid_publishing_themselves() {
    copy_to "$mine/copy"
    allow_publishing "$mine/copy"
    packages_of "$mine/copy" >"$mine/packages"
    jq -r 'select(.publish == ["crates-io"]) | .name' "$mine/packages" | sort >"$mine/open"
    approved | sort | diff - "$mine/open" || fail "not the approved crates"
    test "$(jq -s '[.[] | select(.publish == [])] | length' "$mine/packages")" -eq 2
}

test_manifests_are_complete() {
    packages_of "$root" >"$mine/packages"
    for crate in $(approved); do
        jq -e --arg name "$crate" 'select(.name == $name)
            | .description and .readme == "README.md" and .license == "Apache-2.0"
            and .repository == "https://github.com/semaform/semantic-sdk"
            and .rust_version == "1.91"
            and (.keywords | length) > 0 and (.categories | length) > 0' \
            "$mine/packages" >/dev/null || fail "the manifest of $crate is not complete"
    done
}

test_licences_are_the_same() {
    for crate in $(approved); do
        cmp "$root/LICENSE" "$root/crates/$crate/LICENSE" || fail "$crate"
    done
}

# The first example of the documentation, without hidden lines.
test_readmes_have_the_same_example() {
    for crate in $(approved); do
        sed -n 's|^//! \{0,1\}||p' "$root/crates/$crate/src/lib.rs" |
            awk '/^```/ { if (on) exit; on = 1; next } on && !/^# / && $0 != "#"' >"$mine/library"
        awk '/^```/ { if (on) exit; on = 1; next } on' \
            "$root/crates/$crate/README.md" >"$mine/readme"
        test -s "$mine/readme" || fail "$crate has no example"
        diff "$mine/library" "$mine/readme" || fail "$crate"
        grep -q 'security@semaform\.dev' "$root/crates/$crate/README.md" || fail "$crate: security"
    done
}

test_nothing_publishes() {
    found=$(cd "$root" && grep -rnE 'cargo publish|cargo login|CARGO_REGISTRY_TOKEN|CARGO_REGISTRIES_' \
        release .github --exclude=tests.sh | grep -v 'cargo publish --dry-run' || true)
    test -z "$found" || fail "$found"
}

failed=0
for name in ${*:-$all}; do
    mine=$folder/$name
    mkdir "$mine"
    # Not in a condition, where `set -e` would not work.
    set +e
    (set -eu && "test_$name") >"$folder/output" 2>&1
    status=$?
    set -e
    if [ "$status" -eq 0 ]; then
        echo "ok $name"
    else
        echo "FAILED $name"
        sed 's/^/    /' "$folder/output"
        failed=1
    fi
    rm -rf "$mine"
done
exit "$failed"
