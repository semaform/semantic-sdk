#!/bin/sh
# Packages the approved crates and checks that they can be used without this repository. It
# publishes nothing.
#
#   sh release/check.sh [--allow-dirty] [--steps LIST] [--out FOLDER]
#   sh release/check.sh --release COMMIT --out FOLDER
#   sh release/check.sh --update-consumer-lock [--allow-dirty]
#
# --allow-dirty   checks the files as they are, and not the last commit
# --steps LIST    only these steps, such as 1-4,6. For the tests of this script. Steps 1 to 3 always
#                 run, because the others need them
# --out FOLDER    keeps the source, the packages and the results there. It has to be empty
# --release       packages exactly this commit, which has to allow publishing
# --update-consumer-lock
#                 writes release/consumer/Cargo.lock, with the versions of the root Cargo.lock
#
# SEMAFORM_PRIVATE_WORDS can name a file with one word on each line that no package may have.
set -eu

here=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$here/.." && pwd -P)
. "$here/lib.sh"
need_commands git jq cargo

steps='copy
list
package
private words
contents
tests
outside program
lowest Rust'

usage() {
    echo "$1" >&2
    sed -n '5,7s/^# *//p' "$here/check.sh" >&2
    exit 2
}

dirty= chosen=1-7 out= commit= mode=rehearsal update=
while [ $# -gt 0 ]; do
    case $1 in
        --allow-dirty) dirty=yes ;;
        --update-consumer-lock) update=yes ;;
        --steps | --out | --release)
            test $# -ge 2 || usage "$1 needs a value"
            case $1 in
                --steps) chosen=$2 ;;
                --out) out=$2 ;;
                --release) commit=$2 mode=release ;;
            esac
            shift
            ;;
        *) usage "unknown argument $1" ;;
    esac
    shift
done
wanted=$(printf '%s\n' "$chosen" | tr ',' '\n' | awk -F - '
    !/^[1-7](-[1-7])?$/ { exit 1 }
    $NF < $1 { exit 1 }
    { for (i = $1; i <= $NF; i++) printf " %d", i }') || usage "--steps $chosen is not a list of steps"
wants() {
    case "$wanted " in *" $1 "*) ;; *) return 1 ;; esac
}
if [ "$mode" = release ]; then
    test -n "$commit" || usage "--release needs a commit"
    test -z "$dirty$update" && test "$chosen" = 1-7 && test -n "$out" ||
        usage "--release needs --out, and does not go with --allow-dirty or --steps"
    for name in SEMAFORM_BUILD SEMAFORM_CRATES; do
        test -z "$(printenv "$name")" || usage "a release does not take $name"
    done
fi

if [ -n "$update" ]; then
    test "$chosen" = 1-7 && test -z "$out" || usage "--update-consumer-lock does not go with these"
    wanted=" 1 2 3"
fi

work_folder
step= results=/dev/null
no_configuration_above "$work"
if [ -n "$out" ]; then
    made=
    if [ ! -d "$out" ]; then
        made=yes
        mkdir -p "$out"
    fi
    out=$(cd "$out" && pwd -P)
    case $out/ in
        "$root"/*)
            if [ -n "$made" ]; then rmdir "$out"; fi
            step= results=/dev/null
            die "$out is inside the repository"
            ;;
    esac
    if [ -n "$(ls -A "$out")" ]; then
        step= results=/dev/null
        die "$out is not empty"
    fi
else
    out=$work/out
    mkdir "$out"
fi
results=$out/results.tsv
no_configuration_above "$out"
clean_env
: >"$results"
source=$out/source packages=$out/packages unpacked=$out/unpacked versions=$out/versions.tsv
# The tests of this script share the built dependencies.
build=${SEMAFORM_BUILD:-$work/build}
crates=$(approved)

# Without the version in the folder's name.
plain_names() {
    sed -E 's|^(\./)?([a-z-]+)-[0-9][^/]*/|\2/|'
}

begin copy
if [ "$mode" = release ]; then
    commit=$(git -C "$root" rev-parse --verify "$commit^{commit}") || die "there is no such commit"
    git clone -q --no-hardlinks --no-checkout "$root" "$source"
    git -C "$source" checkout -q --detach "$commit"
    # What differs is not shown, since it could be private.
    diff -r "$here" "$source/release" >/dev/null 2>&1 || die "the scripts are not those of the commit"
else
    # Only once, since another commit can come while this runs.
    original=$(git -C "$root" rev-parse HEAD)
    changes=$(git -C "$root" status --porcelain)
    if [ -n "$changes" ] && [ -z "$dirty" ]; then
        die "there are changes without a commit. Commit them, or use --allow-dirty"
    fi
    mkdir "$source"
    if [ -n "$dirty" ]; then
        copy_files "$root" "$source"
    else
        git -C "$root" archive "$original" | tar -xf - -C "$source"
    fi
    allow_publishing "$source"
    # A package has the ID of its commit. This one comes out the same for the same original.
    when="$(git -C "$root" show -s --format=%ct "$original") +0000"
    git -C "$source" init -q -b rehearsal
    git -C "$source" add -A -f
    GIT_AUTHOR_NAME=rehearsal GIT_AUTHOR_EMAIL=rehearsal@invalid GIT_AUTHOR_DATE=$when \
        GIT_COMMITTER_NAME=rehearsal GIT_COMMITTER_EMAIL=rehearsal@invalid \
        GIT_COMMITTER_DATE=$when git -C "$source" -c core.hooksPath=/dev/null commit -q \
        -m "Rehearsal of $original${changes:+ with changes}"
fi
pass "${commit:-rehearsal of $original${changes:+ with changes}}"

begin list
(cd "$source" && cargo metadata --no-deps --locked --format-version 1) >"$work/workspace.json"
before=
first=
for crate in $crates; do
    jq -e --arg name "$crate" '.packages[] | select(.name == $name)' \
        "$work/workspace.json" >"$work/crate.json" || die "$crate is not in the workspace"
    jq -e '.publish == ["crates-io"]' "$work/crate.json" >/dev/null ||
        die "$crate does not allow publishing"
    for needed in $(jq -r '.dependencies[] | select(.path) | .name' "$work/crate.json"); do
        case " $before " in
            *" $needed "*) ;;
            *) die "$crate needs $needed, which has to come before it in release/crates.txt" ;;
        esac
    done
    version=$(jq -r .version "$work/crate.json")
    if [ -z "$first" ]; then first="$crate $version"; fi
    test "$version" = "${first#* }" || die "$crate has the version $version, and $first"
    old=$(jq -r --arg req "^$version" '.dependencies[] | select(.path and .kind != "dev" and .req != $req)
        | "\(.name) \(.req)"' "$work/crate.json" | head -n 1)
    test -z "$old" || die "$crate asks for $old, and not for ^$version"
    before="$before $crate"
done
printf '%s\n' "$crates" >"$work/approved"
others=$(jq -r '.packages[] | select(.publish != []) | .name' "$work/workspace.json" |
    grep -vxF -f "$work/approved" || true)
test -z "$others" || die "not approved, but publishing is allowed:" $others
pass

begin package
set --
for crate in $crates; do set -- "$@" -p "$crate"; done
(cd "$source" && cargo package --locked --no-verify --target-dir "$work/package" "$@") 1>&2 ||
    die "cargo package failed, see above"
mkdir "$packages" "$unpacked" "$out/contents"
for crate in $crates; do
    version=$(version_of "$source" "$crate")
    printf '%s\t%s\n' "$crate" "$version" >>"$versions"
    name=$crate-$version
    cp "$work/package/package/$name.crate" "$packages/"
    tar -xzf "$packages/$name.crate" -C "$unpacked"
    (cd "$unpacked/$name" && find . -type f | sed 's|^\./||' | LC_ALL=C sort) \
        >"$out/contents/$crate.txt"
    jq_dependencies='.packages[0].dependencies[]
        | select(.path or (.source // "" | startswith("registry+") | not)) | .name'
    (cd "$unpacked/$name" && cargo metadata --no-deps --format-version 1) >"$work/package.json"
    jq -e --arg name "$crate" '.packages[0].name == $name' "$work/package.json" >/dev/null ||
        die "$name is the package of another crate"
    odd=$(jq -r "$jq_dependencies" "$work/package.json")
    test -z "$odd" || die "$name does not take these from a registry:" $odd
done
pass

# Adds a problem. All of them are shown before the check stops.
problem() {
    printf '%s\n' "$*" >>"$work/problems"
}

# look_for WHAT EXPRESSION: finds text in the packages, other than in licences and notices.
look_for() {
    (cd "$unpacked" && grep -arnoE --exclude=LICENSE --exclude=NOTICE -e "$2" .) | plain_names |
        while IFS=: read -r file line text; do
            test "$text" != security@semaform.dev || continue
            if awk -F ' [|] ' -v file="$file" -v text="$text" '
                $1 == file && $2 == text && $3 != "" { found = 1 } END { exit !found }
            ' "$here/allowed-text.txt"; then continue; fi
            problem "$file:$line: $1"
        done
}

contents_of() {
    crate=$1
    package=$unpacked/$crate-$(version_of "$source" "$crate")
    for file in LICENSE README.md; do
        test -f "$package/$file" || problem "$crate has no $file"
    done
    if [ -f "$package/LICENSE" ]; then
        cmp -s "$package/LICENSE" "$source/LICENSE" ||
            problem "$crate/LICENSE is not the one of the repository"
    fi
    awk -v title="## $crate" '
        /^## / { on = ($0 == title) }
        on && /^\| `/ { split($0, cells, " [|] "); print cells[1] }
    ' "$source/docs/provenance.md" | grep -o '`[^`]*`' | tr -d '`' >"$work/patterns" || true
    while IFS= read -r file; do
        case $file in
            *.rs | Cargo.toml | Cargo.toml.orig | Cargo.lock | .cargo_vcs_info.json | README.md | LICENSE)
                continue
                ;;
        esac
        named=
        while IFS= read -r pattern; do
            # shellcheck disable=SC2254
            case $file in $pattern) named=yes ;; esac
        done <"$work/patterns"
        test -n "$named" || problem "docs/provenance.md does not name $crate/$file"
    done <"$out/contents/$crate.txt"
    for folder in "$source/crates/$crate"/tests/fixtures/*/; do
        test -d "$folder" || continue
        folder=tests/fixtures/$(basename "$folder")
        test -d "$package/$folder" || problem "$crate/$folder is not in the package"
    done
    for folder in "$package"/tests/fixtures/*/; do
        test -d "$folder" || continue
        folder=${folder%/}
        label=$crate/tests/fixtures/$(basename "$folder")
        for file in LICENSE NOTICE PROVENANCE.md; do
            test -f "$folder/$file" || problem "$label has no $file"
        done
        test -f "$folder/PROVENANCE.md" || continue
        sed -n 's/^| `\([^`]*\)` |.*/\1/p' "$folder/PROVENANCE.md" | LC_ALL=C sort >"$work/named"
        (cd "$folder" && find . -type f ! -path ./PROVENANCE.md | sed 's|^\./||' |
            LC_ALL=C sort) >"$work/there"
        LC_ALL=C comm -13 "$work/named" "$work/there" | while IFS= read -r file; do
            problem "$label/PROVENANCE.md does not name $file"
        done
        LC_ALL=C comm -23 "$work/named" "$work/there" | while IFS= read -r file; do
            problem "$label/PROVENANCE.md names $file, which is not there"
        done
    done
}

if wants 4; then
    # This comes first, because later messages have names of files.
    begin "private words"
    if [ -z "${SEMAFORM_PRIVATE_WORDS:-}" ]; then
        test "$mode" = rehearsal || die "a release needs SEMAFORM_PRIVATE_WORDS"
        not_run "SEMAFORM_PRIVATE_WORDS names no file"
    else
        test -r "$SEMAFORM_PRIVATE_WORDS" || die "cannot read the file with the private words"
        # Files from Windows have a mark at the end of each line, which no text would match.
        tr -d '\r' <"$SEMAFORM_PRIVATE_WORDS" |
            sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' | grep . >"$work/words" ||
            die "the file with the private words is empty"
        # Neither the words nor the lines are shown, since the output can be public.
        : >"$work/problems"
        for crate in $crates; do
            cd "$unpacked/$crate-$(candidate "$crate")"
            { grep -arniF -f "$work/words" . || true; } | cut -d : -f 1,2 | sed 's|^\./||' |
                while IFS= read -r place; do
                    if printf '%s\n' "$crate/$place" | grep -qiF -f "$work/words"; then
                        problem "a private word is in a file whose name has one too"
                    else
                        problem "a private word is in $crate/$place"
                    fi
                done
            if find . | sed 's|^\./||' | grep -qiF -f "$work/words"; then
                problem "a private word is in the name of a file in $crate"
            fi
        done
        cd "$out"
        if [ -s "$work/problems" ]; then die "$(sort -u "$work/problems")"; fi
        pass "$(wc -l <"$work/words" | tr -d ' ') words"
    fi

    begin contents
    : >"$work/problems"
    for each in $crates; do contents_of "$each"; done
    look_for "a home folder" '(/Users|/home)/[A-Za-z0-9_.-]+|[A-Z]:\\+Users\\+[A-Za-z0-9_.-]+'
    look_for "a private key" '-----BEGIN [A-Z ]*PRIVATE KEY'
    look_for "a mail address" '[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}'
    if [ -s "$work/problems" ]; then die "$(cat "$work/problems")"; fi
    pass
else
    for each in "private words" contents; do
        step=$each
        not_run "not asked for"
    done
fi

if wants 5; then
    begin tests
    : >"$work/problems"
    test -r "$here/not-run.txt" || die "cannot read release/not-run.txt"
    for crate in $(sed -n '/^#/!s/ .*//p' "$here/not-run.txt" | sort -u); do
        jq -e --arg name "$crate" 'any(.packages[]; .name == $name)' "$work/workspace.json" >/dev/null ||
            problem "not-run.txt names $crate, which is not in the workspace"
    done
    for crate in $crates; do
        name=$crate-$(candidate "$crate")
        # A copy, so that the unpacked package stays as it is.
        mkdir -p "$work/tests"
        cp -R "$unpacked/$name" "$work/tests/"
        needed=$(jq -r --arg name "$crate" '.packages[] | select(.name == $name)
            | .dependencies[] | select(.path) | .name' "$work/workspace.json" | sort -u)
        locked=--locked
        if [ -n "$needed" ]; then
            # The lock file changes, because these come from a folder and not from crates.io.
            locked=
            overrides "$work/tests/$name" $needed
        fi
        same_source "$work/tests/$name" "$crate" || die "another $crate or one it needs would be used"
        inventory "$source" "$crate" -p "$crate" --locked >"$work/$crate.workspace"
        inventory "$work/tests/$name" "$crate" $locked >"$work/$crate.package"
        account_for_tests "$crate" "$work/$crate.workspace" "$work/$crate.package" \
            "$here/not-run.txt" >>"$work/problems"
    done
    if [ -s "$work/problems" ]; then die "$(cat "$work/problems")"; fi
    for crate in $crates; do
        name=$crate-$(candidate "$crate")
        locked=--locked
        if [ -e "$work/tests/$name/.cargo/config.toml" ]; then locked=; fi
        (cd "$work/tests/$name" && cargo test $locked --target-dir "$build") >"$work/output" 2>&1 || {
            grep -vE '^ *(Compiling|Downloaded|Running) |\.\.\. ok$' "$work/output" | tail -n 60 >&2
            die "the tests of the package $name fail"
        }
        without_sources "$unpacked/$name/Cargo.lock" >"$work/before"
        without_sources "$work/tests/$name/Cargo.lock" | diff "$work/before" - >&2 ||
            die "the tests of $name ran with other dependencies than those in its lock file"
        echo "$name: $(awk '/^test result: ok/ { sum += $4 } END { print sum }' "$work/output") passed"
    done >"$work/summary" || exit 1
    cat "$work/summary" >&2
    pass "$(paste -sd , - <"$work/summary" | sed 's/,/, /g')"
    not_run_tests >"$work/not-run"
    while IFS='	' read -r step reason; do not_run "$reason"; done <"$work/not-run"
else
    step=tests
    not_run "not asked for"
fi

consumer=$work/consumer

if [ -n "$update" ]; then
    copy_consumer "$consumer"
    # Cargo keeps the versions of this file for all that the program needs, and drops the rest.
    cp "$source/Cargo.lock" "$consumer/Cargo.lock"
    same_source "$consumer" $crates || die "the outside program does not use the packages"
    cp "$consumer/Cargo.lock" "$root/release/consumer/Cargo.lock"
    echo "wrote release/consumer/Cargo.lock"
    results=/dev/null
    exit 0
fi

# The lock file has to fit as it is, and the packages have to be used, before anything of them runs.
check_consumer() {
    (cd "$consumer" && cargo metadata --locked --format-version 1) >/dev/null ||
        die "release/consumer/Cargo.lock does not fit. Run: sh release/check.sh --update-consumer-lock${dirty:+ --allow-dirty}"
    same_source "$consumer" $crates || die "the outside program does not use the packages"
}

if wants 6; then
    begin "outside program"
    copy_consumer "$consumer"
    (cd "$consumer" && cargo metadata --no-deps --format-version 1) >"$work/consumer.json" ||
        die "cannot read the manifest of the outside program"
    for crate in $crates; do
        jq -e --arg name "$crate" 'any(.packages[0].dependencies[];
            .name == $name and .kind == null and .path == null and (.source // "" | startswith("registry+")))' \
            "$work/consumer.json" >/dev/null ||
            die "the outside program does not use $crate from a registry"
        requirement="^$(candidate "$crate")"
        jq -e --arg name "$crate" --arg req "$requirement" \
            '[.packages[0].dependencies[] | select(.name == $name and .kind == null)]
                | length > 0 and all(.[]; .req == $req)' \
            "$work/consumer.json" >/dev/null ||
            die "the outside program does not ask for $crate $requirement"
    done
    check_consumer
    (cd "$consumer" && cargo run --locked --target-dir "$build") >&2 ||
        die "the outside program fails"
    pass
else
    step="outside program"
    not_run "not asked for"
fi

if wants 7; then
    begin "lowest Rust"
    test -d "$consumer" || copy_consumer "$consumer"
    lowest=$(jq -r --arg name "${crates%%[!a-z-]*}" \
        '.packages[] | select(.name == $name) | .rust_version // ""' "$work/workspace.json")
    test -n "$lowest" || die "the crates do not say which Rust version they need"
    # The programs themselves, because `cargo` need not be the one of rustup.
    export RUSTUP_AUTO_INSTALL=0
    lowest_cargo=$(rustup which --toolchain "$lowest" cargo) &&
        lowest_rustc=$(rustup which --toolchain "$lowest" rustc) ||
        die "Rust $lowest is missing. Run: rustup toolchain install $lowest --profile minimal"
    case $("$lowest_rustc" --version) in
        "rustc $lowest."* | "rustc $lowest "*) ;;
        *) die "$lowest_rustc is not Rust $lowest" ;;
    esac
    check_consumer
    (cd "$consumer" && RUSTC=$lowest_rustc "$lowest_cargo" build --locked \
        --target-dir "$build/lowest") >&2 || die "it does not build with Rust $lowest"
    pass "$lowest"
else
    step="lowest Rust"
    not_run "not asked for"
fi
