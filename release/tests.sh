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
export SEMAFORM_BUILD

all=$(sed -n 's/^test_\([a-z0-9_]*\)() {$/\1/p' "$here/tests.sh")
folder=$(mktemp -d)
folder=$(cd "$folder" && pwd -P)
SEMAFORM_BUILD=$folder/build
trap 'rm -rf "$folder"' EXIT
trap 'exit 130' INT TERM

fail() {
    echo "$*" >&2
    exit 1
}

# Copies the files of the working tree that Git knows or would add.
copy_to() {
    mkdir -p "$1"
    copy_files "$root" "$1"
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
    crates=$(approved)
    for crate in $crates; do
        jq -e --arg name "$crate" 'select(.name == $name)
            | .description and .readme == "README.md" and .license == "Apache-2.0"
            and .repository == "https://github.com/semaform/semantic-sdk"
            and .rust_version == "1.91"
            and (.keywords | length) > 0 and (.categories | length) > 0' \
            "$mine/packages" >/dev/null || fail "the manifest of $crate is not complete"
    done
}

test_licences_are_the_same() {
    crates=$(approved)
    for crate in $crates; do
        cmp "$root/LICENSE" "$root/crates/$crate/LICENSE" || fail "$crate"
    done
}

# The first example of the documentation, without hidden lines.
test_readmes_have_the_same_example() {
    crates=$(approved)
    for crate in $crates; do
        sed -n 's|^//! \{0,1\}||p' "$root/crates/$crate/src/lib.rs" |
            awk '/^```/ { if (on) exit; on = 1; next } on && !/^# / && $0 != "#"' >"$mine/library"
        awk '/^```/ { if (on) exit; on = 1; next } on' \
            "$root/crates/$crate/README.md" >"$mine/readme"
        test -s "$mine/readme" || fail "$crate has no example"
        diff "$mine/library" "$mine/readme" || fail "$crate"
        grep -q 'security@semaform\.dev' "$root/crates/$crate/README.md" || fail "$crate: security"
    done
}

# Prints each command that would publish, or could take a token, in the files or folders.
publishing() {
    grep -rnoE 'cargo( +\+[^ ]+)?( +-[^ ]+)* +(publish|login)( +--dry-run)?|CARGO_REGISTR(Y|IES)_[A-Z_]*TOKEN' \
        "$@" | grep -v -e '--dry-run$' || true
}

test_nothing_publishes() {
    found=$(cd "$root" && publishing release .github | grep -v '^release/tests.sh:' || true)
    test -z "$found" || fail "$found"
    printf '%s\n' 'cargo publish --dry-run -p a && cargo publish -p a' 'cargo +stable publish' \
        'cargo --quiet publish' 'cargo login' >"$mine/file"
    test "$(publishing "$mine" | wc -l)" -eq 4 || fail "not all are found"
}

test_an_empty_list_is_an_error() {
    echo '# nothing' >"$mine/list"
    for list in "$mine/list" "$mine/missing"; do
        if (SEMAFORM_CRATES=$list approved); then fail "$list is accepted"; fi
    done
}

# A copy of the repository with one commit, in which a test makes a fault.
repository() {
    copy_to "$mine/copy of it"
    copy="$mine/copy of it"
    git -C "$copy" init -q -b main
    commit_all
}

commit_all() {
    git -C "$copy" add -A -f
    git -C "$copy" -c user.name=test -c user.email=test@invalid -c commit.gpgsign=false \
        -c core.hooksPath=/dev/null commit -q -m "Test"
}

# Runs the check of the copy. Sets `status`.
check() {
    rm -rf "$mine/out"
    set +e
    sh "$copy/release/check.sh" --out "$mine/out" "$@" >"$mine/output" 2>&1
    status=$?
    set -e
}

# expect STEP STATE [TEXT]: the line of the step in the results, and a text in the output.
expect() {
    line=$(grep "^$1	" "$mine/out/results.tsv" || true)
    case $line in
        "$1	$2"*) ;;
        *) fail "expected '$1' to be '$2', but it is '$line'. $(tail -20 "$mine/output")" ;;
    esac
    case $2 in
        failed) test "$status" -ne 0 || fail "it ended without a failure" ;;
    esac
    grep -qF -- "${3:-}" "$mine/output" || fail "'$3' is not in: $(tail -20 "$mine/output")"
}

# Leaves only `semaform-model` to check, which is quicker.
only_the_model() {
    echo semaform-model >"$copy/release/crates.txt"
    for other in expr adbc; do
        replace "crates/semaform-$other/Cargo.toml" 'publish.workspace = true' 'publish = false'
    done
}

# replace FILE OLD NEW: replaces a text that has to be there.
replace() {
    python3 -I - "$copy/$1" "$2" "$3" <<'PY'
import sys
path, old, new = sys.argv[1:]
text = open(path).read()
assert old in text, f"{old!r} is not in {path}"
open(path, "w").write(text.replace(old, new))
PY
}

test_check_passes() {
    repository
    check --steps 1-4
    test "$status" -eq 0 || fail "$(cat "$mine/output")"
    for step in copy list package contents; do expect "$step" passed; done
    for step in tests "outside program" "lowest Rust"; do
        expect "$step" "NOT RUN	not asked for"
    done
    expect "private words" "NOT RUN"
    (cd "$mine/out/packages" && ls *.crate | wc -l | grep -q 3)
}

test_dirty_is_refused() {
    repository
    echo >>"$copy/README.md"
    check --steps 1-4
    expect copy failed "--allow-dirty"
    check --allow-dirty --steps 1-4
    expect contents passed
}

test_the_same_commit_gives_the_same_packages() {
    repository
    check --steps 1-3
    (cd "$mine/out/packages" && cksum *.crate) >"$mine/first"
    sleep 2
    check --steps 1-3
    (cd "$mine/out/packages" && cksum *.crate) | diff "$mine/first" - || fail "they differ"
}

test_wrong_order() {
    repository
    printf 'semaform-expr\nsemaform-model\nsemaform-adbc\n' >"$copy/release/crates.txt"
    check --allow-dirty --steps 1-4
    expect list failed "semaform-expr needs semaform-model, which has to come before it"
}

test_missing_dependency() {
    repository
    printf 'semaform-expr\nsemaform-adbc\n' >"$copy/release/crates.txt"
    check --allow-dirty --steps 1-4
    expect list failed "semaform-expr needs semaform-model, which has to come before it"
    printf 'semaform-model\nsemaform-none\n' >"$copy/release/crates.txt"
    check --allow-dirty --steps 1-4
    expect list failed "semaform-none is not in the workspace"
}

test_path_only() {
    repository
    replace crates/semaform-expr/Cargo.toml ', version = "0.1.0" }' ' }'
    check --allow-dirty --steps 1-4
    expect package failed semaform-model
}

test_no_licence() {
    repository
    replace crates/semaform-expr/Cargo.toml '    "/LICENSE",
' ''
    check --allow-dirty --steps 1-4
    expect contents failed "semaform-expr has no LICENSE"
}

test_another_licence() {
    repository
    echo more >>"$copy/crates/semaform-expr/LICENSE"
    check --allow-dirty --steps 1-4
    expect contents failed "semaform-expr/LICENSE is not the one of the repository"
}

test_unnamed_file() {
    repository
    echo 1 >"$copy/crates/semaform-model/tests/fixtures/new.tsv"
    replace crates/semaform-model/Cargo.toml '    "/LICENSE",
' '    "/LICENSE",
    "/tests/fixtures/new.tsv",
'
    check --allow-dirty --steps 1-4
    expect contents failed "docs/provenance.md does not name semaform-model/tests/fixtures/new.tsv"
}

test_no_fixtures() {
    repository
    replace crates/semaform-expr/Cargo.toml '    "/tests/fixtures/ossie-f04ba81/**",
' ''
    check --allow-dirty --steps 1-4
    expect contents failed "semaform-expr/tests/fixtures/ossie-f04ba81 is not in the package"
}

test_names_with_other_letters() {
    repository
    printf 'x: 1\n' >"$copy/crates/semaform-model/tests/cases/café 1.yaml"
    check --allow-dirty --steps 1-4
    expect contents passed
    grep -q 'tests/cases/café 1.yaml' "$mine/out/contents/semaform-model.txt" || fail "it is lost"
    commit_all
    check --steps 1-4
    grep -q 'tests/cases/café 1.yaml' "$mine/out/contents/semaform-model.txt" || fail "commit"
}

test_a_release_uses_its_own_lists() {
    repository
    allow_publishing "$copy"
    commit_all
    echo 'semaform-model/src/lib.rs | QXZQ | y' >>"$copy/release/allowed-text.txt"
    echo word-that-is-nowhere >"$mine/words"
    SEMAFORM_PRIVATE_WORDS=$mine/words check --release HEAD
    expect copy failed "the scripts are not those of the commit"
    if grep -q QXZQ "$mine/output"; then fail "the text is shown"; fi
}

test_unnamed_fixture() {
    repository
    echo 1 >"$copy/crates/semaform-model/tests/fixtures/ossie-f04ba81/examples/new.yaml"
    check --allow-dirty --steps 1-4
    expect contents failed "ossie-f04ba81/PROVENANCE.md does not name examples/new.yaml"
}

test_missing_fixture() {
    repository
    rm "$copy/crates/semaform-model/tests/fixtures/ossie-f04ba81/examples/minimal.json"
    check --allow-dirty --steps 1-4
    expect contents failed "ossie-f04ba81/PROVENANCE.md names examples/minimal.json, which is not there"
}

# The texts are put together here, so that this file does not have them.
private_text() {
    repository
    printf '// %s\n' "$1" >>"$copy/crates/semaform-model/src/lib.rs"
    line=$(wc -l <"$copy/crates/semaform-model/src/lib.rs" | tr -d ' ')
    check --allow-dirty --steps 1-4
    expect contents failed "semaform-model/src/lib.rs:$line: $2"
}

test_home_folder() {
    private_text "see /Us""ers/somebody/file" "a home folder"
}

test_private_key() {
    private_text "-----BEGIN RSA PRI""VATE KEY----- QXZQ" "a private key"
    if grep -q QXZQ "$mine/output"; then fail "the key is shown"; fi
}

test_mail_address() {
    private_text "somebody@""example.org" "a mail address"
}

test_a_private_word_in_a_name() {
    repository
    mv "$copy/crates/semaform-model/tests/cases/aliases.yaml" \
        "$copy/crates/semaform-model/tests/cases/secret-name.yaml"
    echo 'secret-name inside' >>"$copy/crates/semaform-model/tests/cases/secret-name.yaml"
    printf 'secret-name\n' >"$mine/words"
    SEMAFORM_PRIVATE_WORDS=$mine/words check --allow-dirty --steps 1-4
    expect "private words" failed "the name of a file in semaform-model"
    if grep -qi 'secret-name' "$mine/output" "$mine/out/results.tsv"; then fail "the word is shown"; fi
    expect contents "NOT RUN"
    # A word that is also in the place where it was found.
    printf '// semaform-model/src/\n' >>"$copy/crates/semaform-model/src/lib.rs"
    printf 'semaform-model/src/\n' >"$mine/words"
    SEMAFORM_PRIVATE_WORDS=$mine/words check --allow-dirty --steps 1-4
    expect "private words" failed "a private word is in"
    if grep -qF 'semaform-model/src/' "$mine/output" "$mine/out/results.tsv"; then fail "it is shown"; fi
}

test_private_words() {
    repository
    printf '// The Secret-Name of it\n' >>"$copy/crates/semaform-model/src/lib.rs"
    echo 'secret-name' >"$mine/words"
    SEMAFORM_PRIVATE_WORDS=$mine/words check --allow-dirty --steps 1-4
    expect "private words" failed "semaform-model/src/lib.rs:"
    if grep -qi 'secret-name' "$mine/output"; then fail "the word is shown"; fi
    echo 'another-name' >"$mine/words"
    SEMAFORM_PRIVATE_WORDS=$mine/words check --allow-dirty --steps 1-4
    expect "private words" passed
    test "$status" -eq 0
}

test_empty_word_list() {
    repository
    echo >"$mine/words"
    for list in "$mine/words" "$mine/missing"; do
        SEMAFORM_PRIVATE_WORDS=$list check --steps 1-4
        expect "private words" failed
    done
}

test_old_out_folder() {
    repository
    mkdir "$mine/used"
    echo old >"$mine/used/file"
    if sh "$copy/release/check.sh" --steps 1-4 --out "$mine/used" >"$mine/output" 2>&1; then
        fail "it was accepted"
    fi
    grep -q 'is not empty' "$mine/output"
    test "$(ls -A "$mine/used")" = file
}

test_callers_settings() {
    repository
    mkdir -p "$mine/home" "$mine/working folder"
    printf '[build]\ntarget-dir = "%s"\ntarget = "none"\n' "$mine/wrong" >"$mine/home/config.toml"
    ln -s "${CARGO_HOME:-$HOME/.cargo}/registry" "$mine/home/registry"
    cd "$mine/working folder"
    CARGO_HOME=$mine/home CARGO_TARGET_DIR=$mine/wrong RUSTFLAGS=--none check --steps 1-4
    expect contents passed
    test ! -e "$mine/wrong" || fail "the caller's folder was used"
    test -z "$(ls -A "$mine/working folder")"
}

test_a_configuration_above_is_refused() {
    repository
    mkdir -p "$mine/.cargo"
    echo '[build]' >"$mine/.cargo/config.toml"
    check --steps 1-4
    test "$status" -ne 0
    grep -q "$mine/.cargo/config.toml" "$mine/output" || fail "$(cat "$mine/output")"
}

test_out_in_the_repository_is_refused() {
    repository
    if sh "$copy/release/check.sh" --steps 1-3 --out "$copy/artifacts" >"$mine/output" 2>&1; then
        fail "it was accepted"
    fi
    grep -q 'is inside the repository' "$mine/output" || fail "$(cat "$mine/output")"
    test ! -e "$copy/artifacts" || fail "a folder is left"
    mkdir "$copy/artifacts"
    if sh "$copy/release/check.sh" --steps 1-3 --out "$copy/artifacts" 2>/dev/null; then fail "again"; fi
    test -d "$copy/artifacts" || fail "the caller's folder is gone"
}

test_wrong_arguments() {
    repository
    for wrong in "--none" "--steps 9" "--steps 1-x" "--steps 4-1" "--release HEAD --allow-dirty" \
        "--release HEAD --steps 1-4"; do
        check $wrong
        test "$status" -eq 2 || fail "$wrong gives $status"
    done
    check --release ""
    test "$status" -eq 2 || fail "an empty commit gives $status"
}

test_lost_test() {
    repository
    only_the_model
    replace crates/semaform-model/Cargo.toml '    "/tests/*.rs",' '    "/tests/*.rs",
    "!/tests/public_api.rs",'
    check --allow-dirty --steps 1-3,5
    expect tests failed "semaform-model test/public_api "
    grep -q ' is not in the package$' "$mine/output"
}

test_new_ignored_test() {
    repository
    only_the_model
    printf '\n#[test]\n#[ignore]\nfn never_runs() {}\n' >>"$copy/crates/semaform-model/tests/public_api.rs"
    check --allow-dirty --steps 1-3,5
    expect tests failed "semaform-model test/public_api never_runs is ignored"
}

test_old_entries() {
    repository
    replace release/not-run.txt '| databricks | ignored' '| no_such_test | ignored'
    replace release/not-run.txt 'started by environment_variables' 'started by nobody'
    echo 'semaform-adbc | test/open | a_failure_before_any_option | ignored | wrong' >>"$copy/release/not-run.txt"
    echo 'semaform-adbc | test/open | a_failure_before_any_option | left out' >>"$copy/release/not-run.txt"
    check --allow-dirty --steps 1-3,5
    expect tests failed "semaform-adbc test/real_drivers no_such_test is not ignored"
    for text in "test/real_drivers databricks is ignored" "cannot be started by nobody" \
        "test/open a_failure_before_any_option is not ignored" "not-run.txt has a wrong line"; do
        expect tests failed "$text"
    done
}

test_reads_outside() {
    repository
    only_the_model
    printf '\n#[test]\nfn reads_outside() {\n    std::fs::read_to_string("../../SECURITY.md").unwrap();\n}\n' \
        >>"$copy/crates/semaform-model/tests/public_api.rs"
    check --allow-dirty --steps 1-3,5
    expect tests failed "reads_outside"
    expect tests failed "the tests of the package semaform-model-0.1.0 fail"
}

test_other_version() {
    repository
    replace Cargo.toml 'version = "0.1.0"' 'version = "0.7.0"'
    replace crates/semaform-expr/Cargo.toml 'version = "0.1.0"' 'version = "0.7.0"'
    (cd "$copy" && cargo metadata --offline --format-version 1 >/dev/null)
    check --allow-dirty --steps 1-5
    expect tests passed "semaform-expr-0.7.0"
    expect "semaform-adbc duckdb" "NOT RUN"
}

test_lost_documentation_test() {
    work=$mine/work build=$SEMAFORM_BUILD
    mkdir -p "$work" "$mine/a/src"
    printf '[package]\nname = "a"\nversion = "0.0.0"\nedition = "2024"\n' >"$mine/a/Cargo.toml"
    printf '//! ```\n//! assert!(true);\n//! ```\n#[test]\nfn one() {}\n' >"$mine/a/src/lib.rs"
    inventory "$mine/a" a >"$mine/before"
    sed 's/^\/\/! ```$/\/\/! ```text/' "$mine/a/src/lib.rs" >"$mine/new"
    mv "$mine/new" "$mine/a/src/lib.rs"
    inventory "$mine/a" a >"$mine/after"
    : >"$mine/list"
    account_for_tests a "$mine/before" "$mine/after" "$mine/list" >"$mine/found"
    test "$(cat "$mine/found")" = "a doc src/lib.rs - (line 1) is not in the package" ||
        fail "$(cat "$mine/before" "$mine/found")"
}

# A small world without a network: a tiny `semaform-model` 0.1.0 as a package, a registry in place
# of crates.io that has it in 0.1.0 and 0.1.1, and a program that asks for the version $1.
small_world() {
    work=$mine/work unpacked=$mine/unpacked versions=$mine/versions program=$mine/program
    mkdir -p "$work" "$mine/registry/index/se/ma" "$program/src"
    printf 'semaform-model\t0.1.0\n' >"$versions"
    for version in 0.1.1 0.1.0; do
        package=$unpacked/semaform-model-$version
        mkdir -p "$package/src"
        printf '[package]\nname = "semaform-model"\nversion = "%s"\nedition = "2024"\n' "$version" \
            >"$package/Cargo.toml"
        : >"$package/src/lib.rs"
        (cd "$package" && cargo package --quiet --no-verify --target-dir "$mine/target") 2>/dev/null
        file=$mine/registry/semaform-model-$version.crate
        cp "$mine/target/package/semaform-model-$version.crate" "$file"
        printf '{"name":"semaform-model","vers":"%s","deps":[],"cksum":"%s","features":{},"yanked":false}\n' \
            "$version" "$(checksum "$file")" >>"$mine/registry/index/se/ma/semaform-model"
    done
    printf '[package]\nname = "program"\nversion = "0.0.0"\nedition = "2024"\n[dependencies]\nsemaform-model = "%s"\n' \
        "$1" >"$program/Cargo.toml"
    echo 'fn main() {}' >"$program/src/main.rs"
    # The registry stands in a folder above, so that `overrides` writes a file of its own.
    mkdir "$mine/.cargo"
    printf "[source.crates-io]\nreplace-with = 'small'\n[source.small]\nlocal-registry = '%s'\n" \
        "$mine/registry" >"$mine/.cargo/config.toml"
}

test_other_source() {
    small_world 0.1.0
    if same_source "$program" semaform-model 2>"$mine/error"; then fail "it was accepted"; fi
    grep -q "semaform-model is 0.1.1 from registry+https://github.com/rust-lang/crates.io-index" \
        "$mine/error" || fail "$(cat "$mine/error")"
    rm "$program/Cargo.lock"
    overrides "$program" semaform-model
    same_source "$program" semaform-model
}

test_a_missing_crate() {
    small_world 0.1.0
    sed '/semaform-model/d' "$program/Cargo.toml" >"$mine/new"
    mv "$mine/new" "$program/Cargo.toml"
    same_source "$program"
    if same_source "$program" semaform-model 2>"$mine/error"; then fail "it was accepted"; fi
    grep -q "semaform-model is not used" "$mine/error"
}

test_a_link_is_refused() {
    repository
    ln -s /etc/hosts "$copy/crates/semaform-model/tests/cases/link.yaml"
    check --allow-dirty --steps 1-3
    expect copy failed "link.yaml is a link"
}

test_no_list_of_tests() {
    repository
    only_the_model
    rm "$copy/release/not-run.txt"
    check --allow-dirty --steps 1-3,5
    expect tests failed "cannot read"
}

test_the_list_and_the_crates() {
    repository
    only_the_model
    check --allow-dirty --steps 1-3,5
    expect tests passed
    if grep -q semaform-adbc "$mine/out/results.tsv"; then fail "a crate that was not checked is shown"; fi
    echo 'semaform-none | lib | a | ignored | b' >>"$copy/release/not-run.txt"
    check --allow-dirty --steps 1-3,5
    expect tests failed "not-run.txt names semaform-none, which is not in the workspace"
}

test_a_configuration_above_the_work_is_refused() {
    repository
    mkdir -p "$mine/above/.cargo" "$mine/above/tmp"
    echo '[build]' >"$mine/above/.cargo/config.toml"
    TMPDIR=$mine/above/tmp check --steps 1-3
    test "$status" -ne 0 || fail "it was accepted"
    grep -q "$mine/above/.cargo/config.toml" "$mine/output" || fail "$(cat "$mine/output")"
    test -z "$(ls -A "$mine/above/tmp")" || fail "files are left"
}

test_a_linked_folder_is_refused() {
    repository
    cases=crates/semaform-model/tests/cases
    mv "$copy/$cases" "$mine/elsewhere"
    ln -s "$mine/elsewhere" "$copy/$cases"
    echo "/$cases" >>"$copy/.git/info/exclude"
    check --allow-dirty --steps 1-3
    expect copy failed "$cases is a link"
}

test_a_folder_with_quotes() {
    small_world 0.1.0
    mv "$unpacked" "$mine/Matt's \"new\" \\ builds"
    unpacked="$mine/Matt's \"new\" \\ builds"
    overrides "$program" semaform-model
    same_source "$program" semaform-model
}

test_locked_other_source() {
    small_world 0.1.1
    # The override is there, but does not fit. Cargo only warns.
    overrides "$program" semaform-model
    (cd "$program" && cargo generate-lockfile)
    (cd "$program" && cargo build --locked --target-dir "$mine/target")
    if same_source "$program" semaform-model 2>"$mine/error"; then fail "it was accepted"; fi
    grep -q "semaform-model is 0.1.1 from registry+" "$mine/error" || fail "$(cat "$mine/error")"
}

test_newest_other_source() {
    small_world 0.1.1
    overrides "$program" semaform-model
    (cd "$program" && cargo update)
    if same_source "$program" semaform-model 2>"$mine/error"; then fail "it was accepted"; fi
    grep -q "semaform-model is 0.1.1 from registry+" "$mine/error" || fail "$(cat "$mine/error")"
}

# How Cargo chooses today. A change of that would show here.
test_newest_keeps_ours() {
    small_world 0.1.0
    overrides "$program" semaform-model
    (cd "$program" && cargo update)
    same_source "$program" semaform-model
}

test_consumer_passes() {
    repository
    check --steps 1-4,6,7
    expect "outside program" passed "outside program: ok"
    expect "lowest Rust" passed
    test "$status" -eq 0
}

test_consumer_other_source() {
    repository
    replace release/check.sh 'overrides "$consumer" $crates' 'overrides "$consumer" semaform-expr semaform-adbc'
    # Without a network, so that it does not matter what crates.io has.
    CARGO_NET_OFFLINE=true check --allow-dirty --steps 1-3,6
    expect "outside program" failed
}

test_consumer_lacks_a_crate() {
    repository
    replace release/consumer/Cargo.toml 'semaform-adbc = "0.1.0"
' ''
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program does not use semaform-adbc from a registry"
}

test_consumer_uses_a_folder() {
    repository
    replace release/consumer/Cargo.toml 'semaform-adbc = "0.1.0"' \
        'semaform-adbc = { version = "0.1.0", path = "'"$copy/crates/semaform-adbc"'" }'
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program does not use semaform-adbc from a registry"
}

test_consumer_old_lock() {
    repository
    replace release/consumer/Cargo.lock 'name = "semaform-model"
version = "0.1.0"' 'name = "semaform-model"
version = "0.0.9"'
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "--update-consumer-lock"
    sh "$copy/release/check.sh" --allow-dirty --update-consumer-lock >"$mine/output" 2>&1 ||
        fail "$(cat "$mine/output")"
    cmp "$copy/release/consumer/Cargo.lock" "$root/release/consumer/Cargo.lock"
}

test_consumer_wrong_result() {
    repository
    replace release/consumer/src/main.rs 'OSS043' 'OSS042'
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program fails"
}

test_too_new_for_the_lowest_rust() {
    repository
    # Came with Rust 1.92.
    printf '\n/// New.\npub fn new() -> Box<std::mem::MaybeUninit<u8>> {\n    Box::new_zeroed()\n}\n' \
        >>"$copy/crates/semaform-model/src/lib.rs"
    check --allow-dirty --steps 1-3,6,7
    expect "outside program" passed
    expect "lowest Rust" failed "new_zeroed"
}

test_no_toolchain() {
    repository
    replace Cargo.toml 'rust-version = "1.91"' 'rust-version = "1.85.9"'
    check --allow-dirty --steps 1-3,7
    expect "lowest Rust" failed "rustup toolchain install 1.85.9 --profile minimal"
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
