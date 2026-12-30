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
# Somebody who prepares a release may have set these.
unset SEMAFORM_PRIVATE_WORDS SEMAFORM_CRATES SEMAFORM_ADVISORIES SEMAFORM_INDEX
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml")
# A version that may break callers of the present one.
higher=$(printf '%s\n' "$version" | awk -F . '{ print $1 "." $2 + 1 ".0" }')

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
    test "$(wc -l <"$mine/packages")" -eq 6 || fail "expected 6 packages"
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
    # Real releases are left out, because the copy does not have their tags.
    rm -f "$copy"/docs/releases/[0-9]*.md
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
        failed)
            test "$status" -ne 0 || fail "it ended without a failure"
            grep -qE '^check\.sh: [0-9]+ MB were free$' "$mine/output" || fail "it does not say how much space there was"
            ;;
    esac
    grep -qF -- "${3:-}" "$mine/output" || fail "'$3' is not in: $(tail -20 "$mine/output")"
}

# raise VERSION: gives the crates of the copy another version, but not the outside program.
raise() {
    replace Cargo.toml "
version = \"$version\"" "
version = \"$1\""
    for other in expr dialect; do
        replace "crates/semaform-$other/Cargo.toml" "version = \"$version\"" "version = \"$1\""
    done
}

# Leaves only `semaform-model` to check, which is quicker.
only_the_model() {
    echo semaform-model >"$copy/release/crates.txt"
    for other in expr dialect adbc; do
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
    (cd "$mine/out/packages" && ls *.crate | wc -l | grep -q 4)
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

test_mixed_versions() {
    repository
    replace crates/semaform-adbc/Cargo.toml '
version.workspace = true' "
version = \"$version-other\""
    (cd "$copy" && cargo metadata --offline --format-version 1 >/dev/null)
    check --allow-dirty --steps 1-3
    expect list failed "semaform-adbc has the version $version-other, and semaform-model $version"
}

test_an_old_requirement() {
    repository
    # Cargo accepts this, but it is not what was tested. It refuses a higher second number itself.
    patch=$(printf '%s\n' "$version" | awk -F . '{ print $1 "." $2 "." $3 + 1 }')
    replace Cargo.toml "
version = \"$version\"" "
version = \"$patch\""
    (cd "$copy" && cargo metadata --offline --format-version 1 >/dev/null)
    check --allow-dirty --steps 1-3
    expect list failed "semaform-expr asks for semaform-model ^$version, and not for ^$patch"
    for other in expr dialect; do
        replace "crates/semaform-$other/Cargo.toml" "version = \"$version\"" "version = \"$patch\""
    done
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program does not ask for semaform-model ^$patch"
    printf '\n[dev-dependencies]\nsemaform-model = "%s"\n' "$patch" >"$mine/dev"
    awk -v file="$mine/dev" '/^\[workspace\]/ { while ((getline line <file) > 0) print line; print "" } { print }' \
        "$copy/release/consumer/Cargo.toml" >"$mine/new"
    mv "$mine/new" "$copy/release/consumer/Cargo.toml"
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program does not ask for semaform-model ^$patch"
}

test_path_only() {
    repository
    replace crates/semaform-expr/Cargo.toml ", version = \"$version\" }" ' }'
    check --allow-dirty --steps 1-4
    expect list failed "semaform-expr asks for semaform-model *, and not for ^$version"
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
    unset SEMAFORM_BUILD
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

test_other_forms_of_the_word_list() {
    repository
    printf '// The secret-name\n' >>"$copy/crates/semaform-model/src/lib.rs"
    printf 'secret-name\r\nnowhere-a\r\n' >"$mine/crlf"
    printf '  secret-name \t\nnowhere-a\n' >"$mine/blanks"
    for list in crlf blanks; do
        SEMAFORM_PRIVATE_WORDS=$mine/$list check --allow-dirty --steps 1-4
        expect "private words" failed "a private word is in semaform-model/src/lib.rs:"
    done
    printf 'nowhere-a\r\n\r\nnowhere-b\r\n' >"$mine/words"
    SEMAFORM_PRIVATE_WORDS=$mine/words check --allow-dirty --steps 1-4
    expect "private words" "passed	2 words"
}

test_text_after_a_zero_byte() {
    repository
    file=crates/semaform-model/tests/cases/binary.yaml
    printf 'a\000b\n/Us''ers/somebody/file secret-name\n' >"$copy/$file"
    check --allow-dirty --steps 1-4
    expect contents failed "semaform-model/tests/cases/binary.yaml:2: a home folder"
    echo secret-name >"$mine/words"
    SEMAFORM_PRIVATE_WORDS=$mine/words check --allow-dirty --steps 1-4
    expect "private words" failed "semaform-model/tests/cases/binary.yaml:2"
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
    expect tests failed "the tests of the package semaform-model-$version fail"
}

test_other_version() {
    repository
    raise "$higher"
    (cd "$copy" && cargo metadata --offline --format-version 1 >/dev/null)
    check --allow-dirty --steps 1-5
    expect tests passed "semaform-expr-$higher"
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
    replace release/lib.sh 'overrides "$1" $crates' 'overrides "$1" semaform-expr semaform-dialect semaform-adbc'
    # Without a network, so that it does not matter what crates.io has.
    CARGO_NET_OFFLINE=true check --allow-dirty --steps 1-3,6
    expect "outside program" failed
}

test_consumer_lacks_a_crate() {
    repository
    replace release/consumer/Cargo.toml "semaform-adbc = \"$version\"
" ''
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program does not use semaform-adbc from a registry"
}

# The lock file has a version that the packages do not have. Nothing of it may run.
test_nothing_runs_from_elsewhere() {
    repository
    replace release/lib.sh 'same_source() {' 'same_source() { return 1
'
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program does not use the packages"
    if grep -q 'Compiling' "$mine/output"; then fail "it was built"; fi
    check --allow-dirty --steps 1-3,7
    expect "lowest Rust" failed "the outside program does not use the packages"
    if grep -q 'Compiling' "$mine/output"; then fail "it was built"; fi
}

test_consumer_uses_a_folder() {
    repository
    replace release/consumer/Cargo.toml "semaform-adbc = \"$version\"" \
        "semaform-adbc = { version = \"$version\", path = \"$copy/crates/semaform-adbc\" }"
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "the outside program does not use semaform-adbc from a registry"
}

test_consumer_old_lock() {
    repository
    replace release/consumer/Cargo.lock "name = \"semaform-model\"
version = \"$version\"" 'name = "semaform-model"
version = "0.0.9"'
    check --allow-dirty --steps 1-3,6
    expect "outside program" failed "Run: sh release/check.sh --update-consumer-lock --allow-dirty"
    check --allow-dirty --steps 1-3,7
    expect "lowest Rust" failed "Run: sh release/check.sh --update-consumer-lock --allow-dirty"
    sh "$copy/release/check.sh" --update-consumer-lock --allow-dirty >"$mine/output" 2>&1 ||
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

# Runs the evidence script of the copy with an empty folder `$mine/evidence`. Sets `status`.
evidence() {
    rm -rf "$mine/evidence"
    set +e
    sh "$copy/release/evidence.sh" --out "$mine/evidence" "$@" >"$mine/output" 2>&1
    status=$?
    set -e
}

# reports STEP STATE [TEXT]: a line of the table in the report.
reports() {
    grep -F "| $1 | $2 |" "$mine/evidence/report.md" | grep -qF -- "${3:-}" ||
        fail "no line '$1 $2 ${3:-}' in the report. $(grep '^| ' "$mine/evidence/report.md"; tail -20 "$mine/output")"
}

# Lets the copy publish, in one more commit, and makes a list of private words.
candidate_commit() {
    allow_publishing "$copy"
    commit_all
    echo word-that-is-nowhere >"$mine/words"
}

test_evidence() {
    repository
    database a-crate-that-we-do-not-use
    evidence --steps 1-4
    test "$status" -eq 0 || fail "$(tail -40 "$mine/output")"
    folder=$mine/evidence
    test "$(cd "$folder" && find . -type f | grep -v -e '\.crate$' -e '/contents/' | LC_ALL=C sort | tr '\n' ' ')" = \
        "./NOTICES.md ./SHA256SUMS.REHEARSAL ./report.md ./sbom.cdx.json " || fail "$(find "$folder" -type f)"
    for file in report.md NOTICES.md SHA256SUMS.REHEARSAL; do
        head -n 1 "$folder/$file" | grep -q REHEARSAL || fail "$file is not marked"
    done
    jq -e '.metadata.component | .name == "semaform-sdk" and (.description | contains("REHEARSAL"))' \
        "$folder/sbom.cdx.json" >/dev/null || fail "the SBOM is not marked"
    reports compatibility "NOT RUN" "no earlier release"
    # What this gives depends on the day.
    grep -q '^| newest versions | ' "$folder/report.md"
    reports tests "NOT RUN" "not asked for"

    # Nothing of this computer, and not the outside program.
    if grep -nE 'file:|/Users/|/home/|/tmp|/var/folders|outside-program' -r "$folder" --include='*.md' \
        --include='*.json' --include='SHA*'; then fail "a path"; fi
    jq -e 'all(.components[]; (.licenses | length) > 0)
        and (has("serialNumber") or (.metadata | has("timestamp")) | not)
        and ([.dependencies[].dependsOn[]?] - [.components[]."bom-ref"] == [])' \
        "$folder/sbom.cdx.json" >/dev/null || fail "the SBOM is not complete"

    # The same packages in both, and in what Cargo says.
    (cd "$copy" && cargo tree --locked --target all -e normal,build --prefix none -f '{p}' \
        -p semaform-model -p semaform-expr -p semaform-dialect -p semaform-adbc) | awk 'NF { print $1, substr($2, 2) }' |
        LC_ALL=C sort -u >"$mine/tree"
    jq -r '.components[] | "\(.name) \(.version)"' "$folder/sbom.cdx.json" | LC_ALL=C sort |
        diff "$mine/tree" - || fail "the SBOM differs"
    sed -n 's/^- `\(.*\)`$/\1/p' "$folder/NOTICES.md" | LC_ALL=C sort -u |
        diff "$mine/tree" - || fail "the notices differ"

    # The same again for the same commit.
    mv "$folder" "$mine/first"
    sleep 2
    evidence --steps 1-4
    for each in "$mine/first" "$folder"; do
        grep -vE '^Made on |^\| (known problems|newest versions) ' "$each/report.md" >"$mine/new"
        mv "$mine/new" "$each/report.md"
    done
    diff -r "$mine/first" "$folder" || fail "they differ"
}

test_release_needs_permission() {
    repository
    echo word >"$mine/words"
    unset SEMAFORM_BUILD
    SEMAFORM_PRIVATE_WORDS=$mine/words evidence --release HEAD
    test "$status" -ne 0 || fail "it was accepted"
    grep -q 'does not allow publishing' "$mine/output" || fail "$(cat "$mine/output")"
    test ! -e "$mine/evidence" || fail "something was written"
}

test_release_needs_private_words() {
    repository
    candidate_commit
    unset SEMAFORM_BUILD
    evidence --release HEAD
    test "$status" -ne 0 || fail "it was accepted"
    grep -q 'needs SEMAFORM_PRIVATE_WORDS' "$mine/output" || fail "$(cat "$mine/output")"
    test ! -e "$mine/evidence" || fail "something was written"
}

test_release_refuses_other_settings() {
    repository
    candidate_commit
    export SEMAFORM_PRIVATE_WORDS="$mine/words"
    for wrong in "--steps 1-3" "--only licences"; do
        evidence --release HEAD $wrong
        test "$status" -eq 2 || fail "$wrong gives $status"
    done
    for name in SEMAFORM_ADVISORIES SEMAFORM_BUILD SEMAFORM_CRATES; do
        (
            unset SEMAFORM_BUILD
            export "$name=$mine/none"
            evidence --release HEAD
            test "$status" -eq 2 && grep -q "$name" "$mine/output"
        ) || fail "$name is accepted"
    done
}

test_the_newest_versions_do_not_fit() {
    repository
    echo 'fn main() { none }' >"$copy/release/consumer/src/main.rs"
    commit_all
    evidence --only "newest versions"
    reports "newest versions" failed "does not build or run with them"
    test "$status" -eq 0 || fail "it stops a rehearsal"
    replace release/lib.sh 'overrides "$1" $crates' ':'
    commit_all
    evidence --only "newest versions"
    test "$status" -ne 0 || fail "other packages do not stop it"
}

test_the_report_is_of_the_checked_commit() {
    repository
    replace release/evidence.sh 'out=$(cd "$out" && pwd -P)
' 'out=$(cd "$out" && pwd -P)
git -C "$root" -c user.name=a -c user.email=a@invalid commit -q --allow-empty -m next
'
    commit_all
    checked=$(git -C "$copy" rev-parse HEAD)
    evidence --only compatibility
    test "$checked" != "$(git -C "$copy" rev-parse HEAD)" || fail "the test does nothing"
    grep -qF "Commit \`$checked\`" "$mine/evidence/report.md" || fail "$(cat "$mine/evidence/report.md")"
}

test_no_report_with_a_path() {
    repository
    replace release/evidence.sh 'sums=SHA256SUMS
' 'echo "$HOME" >"$out/sbom.cdx.json"
sums=SHA256SUMS
'
    commit_all
    if sh "$copy/release/evidence.sh" --only compatibility --out "$mine/two words" >"$mine/output" 2>&1; then
        fail "it was accepted"
    fi
    grep -q 'sbom.cdx.json has a path of this computer' "$mine/output" || fail "$(tail -5 "$mine/output")"
    test ! -e "$mine/two words/report.md" || fail "there is a report"
    test -z "$(ls "$mine/two words" | grep SHA)" || fail "there are checksums"
}

test_a_failed_list_of_packages() {
    repository
    replace release/evidence.sh 'cargo tree --locked' 'cargo tree --none'
    commit_all
    evidence --only sbom
    test "$status" -ne 0 || fail "it passed"
    if checksum "$mine/missing"; then fail "a missing file has a checksum"; fi
}

test_release_is_not_changed() {
    repository
    # The tests never ask the real database, so this copy takes another one.
    replace release/evidence.sh 'for name in SEMAFORM_ADVISORIES ' 'for name in '
    database a-crate-that-we-do-not-use
    candidate_commit
    commit=$(git -C "$copy" rev-parse HEAD)
    unset SEMAFORM_BUILD
    SEMAFORM_PRIVATE_WORDS=$mine/words evidence --release HEAD
    folder=$mine/evidence
    test -e "$folder/report.md" || fail "there is no report. $(tail -40 "$mine/output")"
    # The newest versions of others depend on the day.
    if grep '| failed |' "$folder/report.md" | grep -v '^| newest versions '; then fail "see above"; fi
    if grep -rl REHEARSAL "$folder" --include='*.md' --include='*.json' --include='SHA*' --exclude-dir=source; then
        fail "it is marked as a rehearsal"
    fi
    grep -q "$commit" "$folder/report.md"
    test -z "$(git -C "$folder/source" status --porcelain)" || fail "the source was changed"
    for file in "$folder"/packages/*.crate; do
        tar -xzOf "$file" "$(basename "$file" .crate)/.cargo_vcs_info.json" |
            jq -e --arg commit "$commit" '.git.sha1 == $commit and (.git | has("dirty") | not)' >/dev/null ||
            fail "$file is not of the commit"
    done
    (cd "$folder/source" && cargo publish --dry-run --no-verify --locked -p semaform-model \
        --target-dir "$mine/dry")
    sum=$(checksum "$(find "$mine/dry" -name 'semaform-model-*.crate' | head -n 1)")
    sums=$folder/SHA256SUMS
    if grep -q '^| newest versions | failed ' "$folder/report.md"; then
        test ! -e "$sums" || fail "a failed release has a plain SHA256SUMS"
        sums=$sums.FAILED
    fi
    grep -q "^$sum  packages/semaform-model-" "$sums" || fail "another checksum"
}

test_new_licence() {
    repository
    sh "$copy/release/evidence.sh" --licences >"$mine/output" 2>&1 || fail "$(cat "$mine/output")"
    replace release/deny.toml '    "ISC",
' ''
    commit_all
    if sh "$copy/release/evidence.sh" --licences >"$mine/output" 2>&1; then fail "it was accepted"; fi
    grep -q libloading "$mine/output" || fail "$(cat "$mine/output")"
}

test_licences_are_those_of_the_audit() {
    documented=$(sed -n '/^## Dependencies/,/^## Decisions/s/^| \([A-Z][A-Za-z0-9.-]*\)[ ,].*/\1/p' "$root/docs/provenance.md" |
        grep -v '^Licence$' | LC_ALL=C sort)
    for file in deny about; do
        sed -nE '/^(allow|accepted) = \[/,/^]/s/^    "(.*)",$/\1/p' "$root/release/$file.toml" >"$mine/list" 2>/dev/null
        test "$(LC_ALL=C sort "$mine/list")" = "$documented" || fail "$file.toml has others: $(cat "$mine/list")"
    done
}

test_wrong_tools() {
    repository
    mkdir "$mine/bin"
    printf '#!/bin/sh\necho cargo-deny 0.0.1\n' >"$mine/bin/cargo-deny"
    chmod +x "$mine/bin/cargo-deny"
    version=$(sed -n 's/^cargo-deny \([0-9.]*\).*/\1/p' "$copy/release/tools.txt")
    if PATH=$mine/bin:$PATH sh "$copy/release/evidence.sh" --licences >"$mine/output" 2>&1; then
        fail "another version is accepted"
    fi
    grep -q "cargo install --locked cargo-deny --version $version" "$mine/output" || fail "$(cat "$mine/output")"
    replace release/tools.txt "cargo-deny $version" "cargo-none 1.2.3"
    if sh "$copy/release/evidence.sh" --licences >"$mine/output" 2>&1; then fail "a missing tool is accepted"; fi
    grep -q "cargo-deny is not in release/tools.txt" "$mine/output" || fail "$(cat "$mine/output")"
}

# A record that says that the model, and only the model, is public in the present version. $1 is its state, and $2 that of `semaform-expr`.
record() {
    mkdir -p "$copy/docs/releases"
    printf '| Crate | State | Since | Checksum on crates.io |\n|---|---|---|---|\n| semaform-model | %s | 2027-01-01 | 0 |\n| semaform-expr | %s | | |\n' \
        "$1" "${2:-absent}" >"$copy/docs/releases/$version.md"
}

test_compatibility() {
    repository
    record different
    commit_all
    evidence --only compatibility
    reports "compatibility semaform-model" "NOT RUN" "compare them by hand"
    test "$status" -eq 0

    record public
    commit_all
    evidence --only compatibility
    reports "compatibility" failed "git fetch --tags"
    test "$status" -ne 0

    git -C "$copy" tag "v$version"
    printf '\n/// Old.\npub fn old_function() {}\n' >>"$copy/crates/semaform-model/src/lib.rs"
    git -C "$copy" -c user.name=test -c user.email=test@invalid commit -q -a -m old
    git -C "$copy" tag -f "v$version" >/dev/null
    git -C "$copy" -c user.name=test -c user.email=test@invalid revert --no-edit HEAD >/dev/null
    evidence --only compatibility
    reports "compatibility semaform-model" failed "$version"
    reports "compatibility semaform-expr" "NOT RUN" "not public yet"
    grep -q old_function "$mine/output" || fail "it does not name the function"
    test "$status" -ne 0

    raise "$higher"
    record public different
    (cd "$copy" && cargo metadata --offline --format-version 1 >/dev/null)
    commit_all
    evidence --only compatibility
    reports "compatibility semaform-model" passed "$version"
    reports "compatibility semaform-expr" "NOT RUN" "compare them by hand"
    reports "compatibility" "NOT RUN"
    test "$status" -eq 0 || fail "$(tail -20 "$mine/output")"
}

# A made-up database with a problem in the crate $1. The tests never ask the real one.
database() {
    rm -rf "$mine/db" "$mine/db-copy"
    mkdir -p "$mine/db/crates/$1"
    printf '```toml\n[advisory]\nid = "RUSTSEC-2020-9999"\npackage = "%s"\ndate = "2020-01-01"\n\n[versions]\npatched = []\n```\n\n# Made up\n\nFor a test.\n' \
        "$1" >"$mine/db/crates/$1/RUSTSEC-2020-9999.md"
    git -C "$mine/db" init -q -b main
    git -C "$mine/db" add -A
    git -C "$mine/db" -c user.name=test -c user.email=test@invalid -c commit.gpgsign=false commit -q -m db
    printf '[advisories]\ndb-urls = ["https://advisories.invalid/db"]\ndb-path = "%s"\n' "$mine/db-copy" >"$mine/advisories.toml"
    export SEMAFORM_ADVISORIES="$mine/advisories.toml" GIT_CONFIG_COUNT=1 \
        GIT_CONFIG_KEY_0="url.file://$mine/db.insteadOf" GIT_CONFIG_VALUE_0=https://advisories.invalid/db
}

test_known_problems() {
    repository
    database libloading
    evidence --only "known problems"
    test "$status" -ne 0 || fail "it passed"
    reports "known problems" failed "RUSTSEC-2020-9999 in libloading"
    test -e "$mine/evidence/SHA256SUMS.FAILED" || fail "the checksums do not say that something failed"
    database a-crate-that-we-do-not-use
    evidence --only "known problems"
    test "$status" -eq 0 || fail "$(tail -20 "$mine/output")"
    reports "known problems" passed "$(git -C "$mine/db" rev-parse HEAD)"
    database libloading
    rm -rf "$mine/db"
    evidence --only "known problems"
    test "$status" -ne 0 || fail "it passed without a database"
    reports "known problems" failed "could not be checked"
}

# Serves the folder `$mine/index` in place of the index of crates.io.
index() {
    mkdir -p "$mine/index/se/ma"
    python3 -I -u - "$mine/index" >"$mine/port" 2>/dev/null <<'PY' &
import functools, http.server, sys
class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith("/broken/"):
            self.send_error(500)
        else:
            super().do_GET()
handler = functools.partial(Handler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
print(server.server_port)
server.serve_forever()
PY
    server=$!
    trap 'kill "$server" 2>/dev/null || true' EXIT
    until [ -s "$mine/port" ]; do
        kill -0 "$server"
        sleep 0.1
    done
    export SEMAFORM_INDEX="http://127.0.0.1:$(cat "$mine/port")"
    for crate in model expr dialect adbc; do
        echo "$(sum_of $crate)  packages/semaform-$crate-0.1.0.crate"
    done >"$mine/SHA256SUMS"
}

# A made-up checksum for `model`, `expr` or `adbc`.
sum_of() {
    printf '%s' "$1" >"$mine/for-sum"
    checksum "$mine/for-sum"
}

# public CRATE VERSION CHECKSUM YANKED: adds a version to the index.
public() {
    printf '{"name":"semaform-%s","vers":"%s","deps":[],"cksum":"%s","features":{},"yanked":%s}\n' \
        "$@" >>"$mine/index/se/ma/semaform-$1"
}

# states EXIT MODEL EXPR DIALECT ADBC [TEXT]
states() {
    status=0
    sh "$here/published.sh" 0.1.0 "$mine/SHA256SUMS" >"$mine/output" 2>"$mine/error" || status=$?
    test "$(cut -f 1 "$mine/output" | tr '\n' ' ')" = "semaform-model semaform-expr semaform-dialect semaform-adbc " ||
        fail "$(cat "$mine/output" "$mine/error")"
    found="$status $(cut -f 2 "$mine/output" | paste -sd ' ' -)"
    test "$found" = "$1 $2 $3 $4 $5" || fail "it says $found. $(cat "$mine/error")"
    grep -qF -- "${6:-}" "$mine/error" || test -z "${6:-}" || fail "$(cat "$mine/error")"
}

test_nothing_public() {
    index
    states 3 absent absent absent absent
}

test_all_public() {
    index
    for crate in model expr dialect adbc; do
        public $crate 0.0.9 "$(sum_of other)" false
        public $crate 0.1.0 "$(sum_of $crate)" false
    done
    states 0 same same same same
}

test_stopped_after_the_first() {
    index
    public model 0.1.0 "$(sum_of model)" false
    states 3 same absent absent absent
}

test_another_checksum() {
    index
    public model 0.1.0 "$(sum_of other)" false
    states 1 different absent absent absent "Stop. Upload nothing more."
}

test_withdrawn() {
    index
    public model 0.1.0 "$(sum_of model)" true
    states 4 withdrawn absent absent absent "Stop. The owner has to decide."
}

test_withdrawn_and_different() {
    index
    public model 0.1.0 "$(sum_of other)" true
    states 1 different absent absent absent "Stop. Upload nothing more."
}

test_other_version_only() {
    index
    public model 0.0.9 "$(sum_of model)" false
    states 3 absent absent absent absent
}

test_no_index() {
    index
    address=$SEMAFORM_INDEX
    SEMAFORM_INDEX=$address/broken
    states 2 unknown unknown unknown unknown "Ask again"
    kill "$server"
    wait "$server" || true
    SEMAFORM_INDEX=$address
    states 2 unknown unknown unknown unknown "Ask again"
}

test_broken_answer() {
    index
    echo '<html>Sign in</html>' >"$mine/index/se/ma/semaform-model"
    echo '{"name":"another","vers":"0.1.0","cksum":"0","yanked":false}' >"$mine/index/se/ma/semaform-expr"
    : >"$mine/index/se/ma/semaform-dialect"
    : >"$mine/index/se/ma/semaform-adbc"
    states 2 unknown unknown unknown unknown "the answer cannot be read"
    rm "$mine"/index/se/ma/*
    public model 0.1.0+build+extra "$(sum_of model)" false
    states 2 unknown absent absent absent "the answer cannot be read"
    rm "$mine"/index/se/ma/*
    public model "" "$(sum_of model)" false
    public expr 0.1.0 "" false
    public dialect 0.1.0 "$(sum_of dialect)" false
    public adbc 0.1.0 "$(sum_of adbc)" false
    states 2 unknown unknown same same "the answer cannot be read"
}

test_wrong_sums() {
    index
    refused() {
        status=0
        sh "$here/published.sh" "$@" >"$mine/output" 2>"$mine/error" || status=$?
        test "$status" -eq 2 && test ! -s "$mine/output" || fail "it gives $status for $*"
    }
    cp "$mine/SHA256SUMS" "$mine/SHA256SUMS.REHEARSAL"
    refused 0.1.0 "$mine/SHA256SUMS.REHEARSAL"
    refused 0.1.1 "$mine/SHA256SUMS"
    refused 0.1 "$mine/SHA256SUMS"
    refused 0.1.0
    echo semaform-model >"$mine/list"
    # In a subshell, since the setting would stay for the calls below.
    (
        export SEMAFORM_CRATES="$mine/list"
        refused 0.1.0 "$mine/SHA256SUMS"
    )
    mkdir "$mine/a" "$mine/b"
    { echo '# REHEARSAL'; cat "$mine/SHA256SUMS"; } >"$mine/a/SHA256SUMS"
    refused 0.1.0 "$mine/a/SHA256SUMS"
    grep -v adbc "$mine/SHA256SUMS" >"$mine/b/SHA256SUMS"
    refused 0.1.0 "$mine/b/SHA256SUMS"
    { cat "$mine/SHA256SUMS"; echo "$(sum_of x)  packages/semaform-x-0.1.0.crate"; } >"$mine/b/SHA256SUMS"
    refused 0.1.0 "$mine/b/SHA256SUMS"
}

test_no_jq() {
    mkdir "$mine/bin"
    for name in awk basename cargo cat curl cut dirname env git grep mkdir mktemp rm sed sh; do
        ln -s "$(command -v "$name")" "$mine/bin/"
    done
    : >"$mine/SHA256SUMS"
    for script in "check.sh" "evidence.sh --licences" "published.sh 0.1.0 $mine/SHA256SUMS"; do
        # shellcheck disable=SC2086
        status=0
        PATH=$mine/bin sh "$here/"$script >"$mine/output" 2>&1 || status=$?
        case $script in
            published*) test "$status" -eq 2 || fail "$script gives $status, which means something else" ;;
            *) test "$status" -ne 0 || fail "$script passed" ;;
        esac
        grep -q "jq is missing" "$mine/output" || fail "$script: $(cat "$mine/output")"
    done
}

# Some tests change the lock file without a network, for which every crate has to be there.
(cd "$root" && cargo fetch --locked --quiet)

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
