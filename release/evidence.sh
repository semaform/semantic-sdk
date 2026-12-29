#!/bin/sh
# Checks the packages with `check.sh` and writes down what somebody needs to approve a release. It
# publishes nothing.
#
#   sh release/evidence.sh --out FOLDER
#   sh release/evidence.sh --release COMMIT --out FOLDER
#   sh release/evidence.sh --licences
#
# Without --release, everything is marked as a rehearsal. A release needs a commit that allows
# publishing, and SEMAFORM_PRIVATE_WORDS as in `check.sh`.
#
# --licences      only checks the licences and sources of the dependencies
#
# For the tests of this script:
#
# --only STEP     only this step, after steps 1 to 3 of `check.sh`
# --steps LIST    only these steps of `check.sh`
# SEMAFORM_ADVISORIES names another configuration for the check of known problems
set -eu

here=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$here/.." && pwd -P)
. "$here/lib.sh"
need_commands git jq cargo

steps='licences
known problems
newest versions
notices
sbom
compatibility'

usage() {
    echo "$1" >&2
    sed -n '5,7s/^# *//p' "$here/evidence.sh" >&2
    exit 2
}

out= commit= mode=rehearsal only= checks=1-7
while [ $# -gt 0 ]; do
    case $1 in
        --licences) only=licences ;;
        --out | --release | --only | --steps)
            test $# -ge 2 || usage "$1 needs a value"
            case $1 in
                --out) out=$2 ;;
                --release) commit=$2 mode=release ;;
                --only) only=$2 checks=1-3 ;;
                --steps) checks=$2 ;;
            esac
            shift
            ;;
        *) usage "unknown argument $1" ;;
    esac
    shift
done
if [ -n "$only" ]; then
    checks=1-3
    printf '%s\n' "$steps" | grep -qxF -e "$only" || usage "there is no step '$only'"
else
    test -n "$out" || usage "--out is missing"
fi
if [ "$mode" = release ]; then
    test -n "$commit" || usage "--release needs a commit"
    test -z "$only" && test "$checks" = 1-7 || usage "--release makes all steps"
    for name in SEMAFORM_ADVISORIES SEMAFORM_BUILD SEMAFORM_CRATES; do
        test -z "$(printenv "$name")" || usage "a release does not take $name"
    done
    # A name such as HEAD can move while this runs.
    commit=$(git -C "$root" rev-parse --verify "$commit^{commit}") || exit 1
    git -C "$root" show "$commit:Cargo.toml" | grep -qxF 'publish = ["crates-io"]' || {
        echo "$commit does not allow publishing" >&2
        exit 1
    }
    test -r "${SEMAFORM_PRIVATE_WORDS:-}" || {
        echo "a release needs SEMAFORM_PRIVATE_WORDS" >&2
        exit 1
    }
fi
wants() {
    test -z "$only" || test "$only" = "$1"
}

git_settings=${GIT_CONFIG_COUNT:-0}
work_folder
results=$work/results.tsv
: >"$results"
clean_env
build=${SEMAFORM_BUILD:-$work/build}

# need TOOL: the tool is there in the version of `tools.txt`.
need() {
    line=$(grep "^$1 " "$here/tools.txt") || {
        echo "$1 is not in release/tools.txt" >&2
        exit 1
    }
    read -r tool version arguments <<LINE
$line
LINE
    found=$(cargo "${tool#cargo-}" --version 2>/dev/null | sed -n '1s/.* //p')
    test "$found" = "$version" || {
        echo "$tool $version is needed, and not '$found'. Run:" >&2
        echo "cargo install --locked $tool --version $version $arguments" >&2
        exit 1
    }
}
if wants licences || wants "known problems"; then need cargo-deny; fi
if wants notices || wants sbom; then
    need cargo-about
    need cargo-cyclonedx
fi
if wants compatibility; then need cargo-semver-checks; fi

out=${out:-$work/out}
if [ "$mode" = release ]; then
    sh "$here/check.sh" --release "$commit" --out "$out"
else
    sh "$here/check.sh" --steps "$checks" --out "$out"
fi
out=$(cd "$out" && pwd -P)
source=$out/source unpacked=$out/unpacked versions=$out/versions.tsv
crates=$(approved)
sdk=$(candidate "${crates%%[!a-z-]*}")
original=$(sed -n 's/^copy	passed	//p' "$out/results.tsv" | grep -oE '[0-9a-f]{40}')
marked=
if [ "$mode" = rehearsal ]; then marked="REHEARSAL, not for a release. "; fi

consumer=$work/consumer
if [ "$only" != compatibility ]; then
    copy_consumer "$consumer"
    same_source "$consumer" $crates || {
        echo "the outside program does not use the packages" >&2
        exit 1
    }
fi

# flaw REASON: the step failed. The others still run, so that the report has everything.
flaws=
flaw() {
    echo "$step: $1" >&2
    result failed "$1"
    flaws=yes
}

if wants licences; then
    begin licences
    if (cd "$consumer" && cargo deny --locked --config "$here/deny.toml" check licenses sources) >&2; then
        pass
    else
        flaw "a licence or a source is not accepted, see above"
    fi
fi

if wants "known problems"; then
    begin "known problems"
    configuration=${SEMAFORM_ADVISORIES:-$here/deny.toml}
    status=0
    (
        cd "$consumer"
        if [ -n "${SEMAFORM_ADVISORIES:-}" ]; then export GIT_CONFIG_COUNT="$git_settings"; fi
        cargo deny --locked --format json --config "$configuration" check advisories
    ) >"$work/problems.json" 2>&1 || status=$?
    cat "$work/problems.json" >&2
    found=$(jq -rR 'fromjson? | .fields.advisory // empty | "\(.id) in \(.package)"' "$work/problems.json" |
        LC_ALL=C sort -u | paste -sd , - | sed 's/,/, /g')
    database=$(sed -n 's/^db-path = "\(.*\)"$/\1/p' "$configuration")
    database=$(find "${database:-$CARGO_HOME/advisory-dbs}" -maxdepth 2 -name .git 2>/dev/null | head -n 1)
    if [ -n "$found" ]; then
        flaw "$found"
    elif [ "$status" -ne 0 ] || [ -z "$database" ]; then
        flaw "they could not be checked, see above"
    else
        pass "RustSec database at $(git --git-dir "$database" rev-parse HEAD)"
    fi
fi

if wants "newest versions"; then
    begin "newest versions"
    newest=$work/newest
    copy_consumer "$newest"
    (cd "$newest" && cargo update) >&2 || die "cargo update failed"
    same_source "$newest" $crates || die "with the newest versions, the packages are not used"
    if (cd "$newest" && cargo run --locked --target-dir "$build/newest") >&2; then
        pass
    elif [ "$mode" = release ]; then
        flaw "the outside program does not build or run with them"
    else
        # That can come from a new version of others, which is no reason to stop a rehearsal.
        result failed "the outside program does not build or run with them"
    fi
fi

# What Cargo builds for the outside program on any platform, without the program itself.
packages_in_use() {
    (cd "$consumer" && cargo tree --locked --target all -e normal,build --prefix none -f '{p}') \
        >"$work/tree" || return 1
    awk 'NF && $1 != "outside-program" { print $1 " " substr($2, 2) }' "$work/tree" | LC_ALL=C sort -u
    for crate in $crates; do grep -q "^$crate v" "$work/tree" || return 1; done
}

about="This is about the crates $(printf '%s' "$crates" | tr '\n' ' ' | sed 's/ /, /g') in version $sdk and all \
that they need, for building and for running, on all platforms. A program contains only what its own \
platform needs. The versions are those that were tested. A program that uses the crates can get \
others, and then needs a list of its own."

if wants notices || wants sbom; then
    packages_in_use >"$work/in-use" || die "cargo tree failed"
    (cd "$consumer" && cargo about generate --config "$here/about.toml" --format json --locked \
        --offline --fail) >"$work/about.json" || die "the licences could not be found out"
    (cd "$consumer" && cargo metadata --locked --format-version 1) >"$work/graph.json"
fi

if wants notices; then
    begin notices
    {
        echo "# ${marked}Licences and notices"
        printf '\n%s\n\n' "$about"
        jq -r '.licenses | map(.used_by |= (map(.crate | "- `\(.name) \(.version)`") | unique))
            | sort_by(.id, .used_by, .text)[]
            | "## \(.name)\n\n\(.used_by | join("\n"))\n\n````text\n\(.text | rtrimstr("\n"))\n````\n"' \
            "$work/about.json"
        # The Apache License asks for these too.
        while read -r name version; do
            manifest=$(jq -r --arg name "$name" --arg version "$version" '.packages[]
                | select(.name == $name and .version == $version) | .manifest_path' "$work/graph.json")
            find "$(dirname "$manifest")" -type f -iname 'NOTICE*' | LC_ALL=C sort | while IFS= read -r file; do
                printf '## Notice in `%s`\n\n````text\n' "$name $version"
                cat "$file"
                printf '\n````\n\n'
            done
        done <"$work/in-use"
    } >"$out/NOTICES.md"
    sed -n 's/^- `\(.*\)`$/\1/p' "$out/NOTICES.md" | LC_ALL=C sort -u | diff "$work/in-use" - >&2 ||
        die "the notices do not have the packages that Cargo uses"
    pass "$(wc -l <"$work/in-use" | tr -d ' ') packages"
fi

if wants sbom; then
    begin sbom
    (cd "$consumer" && cargo cyclonedx --quiet --format json --target all --override-filename sbom)
    # Without what depends on this computer and on the time, and without the packages that the
    # tool lists although no enabled feature needs them.
    jq --rawfile used "$work/in-use" --arg version "$sdk" --arg about "$marked$about Those \
marked \"excluded\" are needed only for building." '
        ($used | split("\n") | map(select(. != "") | sub(" "; "@"))) as $used
        | def short: sub(" .*$"; "") | sub("^.*#"; "") | "pkg:cargo/" + .;
        def kept: ltrimstr("pkg:cargo/") as $name | any($used[]; . == $name);
        (.metadata.component."bom-ref") as $program
        | (.dependencies | map(select(.ref == $program))[0].dependsOn | map(short) | sort) as $ours
        | del(.serialNumber, .metadata.timestamp)
        | .metadata.component = {
            type: "library", "bom-ref": "semaform-sdk", name: "semaform-sdk", version: $version,
            description: $about, licenses: [{expression: "Apache-2.0"}]}
        | .components |= (map(."bom-ref" |= short | .purl = ."bom-ref" | del(.components)
            | select(."bom-ref" | kept)) | sort_by(."bom-ref"))
        | .dependencies |= ([{ref: "semaform-sdk", dependsOn: $ours}] + (map(select(.ref != $program)
            | .ref |= short | select(.ref | kept)
            | if .dependsOn then .dependsOn |= (map(short | select(kept)) | sort) else . end)
            | sort_by(.ref)))
    ' "$consumer/sbom.json" >"$out/sbom.cdx.json"
    jq -r '.components[] | "\(.name) \(.version)"' "$out/sbom.cdx.json" | LC_ALL=C sort |
        diff "$work/in-use" - >&2 || die "the SBOM does not have the packages that Cargo uses"
    without=$(jq -r '.components[] | select((.licenses | length) == 0) | .name' "$out/sbom.cdx.json")
    test -z "$without" || die "no licence is known for" $without
    pass "$(wc -l <"$work/in-use" | tr -d ' ') packages"
fi

# The newest version whose record says that the crate is public, and its state.
last_public() {
    for record in "$source"/docs/releases/[0-9]*.md; do
        test -f "$record" || continue
        state=$(sed -nE "s/^\| *$1 *\| *(public|different) *\|.*/\1/p" "$record")
        if [ -n "$state" ]; then echo "$(basename "$record" .md) $state"; fi
    done | sort -t . -k 1,1n -k 2,2n -k 3,3n | tail -n 1
}

if wants compatibility; then
    begin compatibility
    : >"$work/compared"
    for crate in $crates; do
        baseline=$(last_public "$crate")
        state=${baseline#* }
        baseline=${baseline% *}
        if [ -z "$baseline" ]; then
            printf '%s\tNOT RUN\tnot public yet\n' "$crate"
        elif [ "$state" = different ]; then
            printf '%s\tNOT RUN\twhat is public as %s is not what its tag has, so compare them by hand\n' \
                "$crate" "$baseline"
        elif ! git -C "$root" rev-parse -q --verify "refs/tags/v$baseline" >/dev/null; then
            printf '%s\tfailed\tthere is no tag v%s. Run: git fetch --tags\n' "$crate" "$baseline"
        else
            old=$work/baseline-$baseline
            if [ ! -d "$old" ]; then
                mkdir "$old"
                git -C "$root" archive "v$baseline" | tar -xf - -C "$old"
            fi
            if CARGO_TARGET_DIR=$build/compatibility cargo semver-checks \
                --manifest-path "$source/crates/$crate/Cargo.toml" --baseline-root "$old/crates/$crate" >&2; then
                printf '%s\tpassed\tcompared with %s\n' "$crate" "$baseline"
            else
                printf '%s\tfailed\tnot compatible with %s, or not comparable, see above\n' "$crate" "$baseline"
            fi
        fi
    done >"$work/compared"
    if ! grep -qv '	not public yet$' "$work/compared"; then
        not_run "no earlier release"
    else
        if grep -q '	failed	' "$work/compared"; then
            flaw "$(sed -n 's/^\([^	]*\)	failed	/\1: /p' "$work/compared" | paste -sd ';' - | sed 's/;/; /g')"
        elif grep -q ' by hand$' "$work/compared"; then
            not_run "one crate has to be compared by hand"
        else
            pass
        fi
        sed 's/^/compatibility /' "$work/compared" >>"$results"
    fi
fi

printf '%s\n' "$steps" | while IFS= read -r step; do
    if ! wants "$step"; then not_run "not asked for"; fi
done

sums=SHA256SUMS
{
    if [ "$mode" = rehearsal ]; then echo "# REHEARSAL, not for a release"; fi
    for crate in $crates; do
        file=packages/$crate-$(candidate "$crate").crate
        sum=$(checksum "$out/$file") || exit 1
        echo "$sum  $file"
    done
} >"$work/sums"
# `published.sh` takes only the plain name.
if [ -n "$flaws" ]; then
    sums=$sums.FAILED
elif [ "$mode" = rehearsal ]; then
    sums=$sums.REHEARSAL
fi

{
    echo "# ${marked}Evidence for $sdk"
    echo
    echo "Commit \`$original\`"
    echo
    echo "Made on $(date -u '+%Y-%m-%d at %H:%M UTC')"
    echo
    echo "| Check | Result | Details |"
    echo "|---|---|---|"
    cat "$out/results.tsv" "$results" | sed -e 's/|/\\|/g' | awk -F '\t' '{ print "| " $1 " | " $2 " | " $3 " |" }'
    echo
    echo "A line with NOT RUN is not a pass. Somebody has to decide whether that is acceptable."
    echo
    echo "## Checksums"
    echo
    grep -v '^#' "$work/sums" | sed 's/^/    /'
    echo
    echo "## Made with"
    echo
    echo "- $(uname -sm)"
    echo "- $(cargo --version)"
    echo "- $(rustc --version)"
    sed -n 's/^\([a-z].*\)/- \1/p' "$here/tools.txt" | cut -d ' ' -f 1-3
} >"$work/report.md"

for file in "$work/report.md" "$work/sums" "$out"/*.md "$out"/*.json; do
    test -e "$file" || continue
    status=0
    grep -qF -e "$out" -e "$work" -e "$HOME" "$file" || status=$?
    test "$status" -eq 1 || {
        echo "$(basename "$file") has a path of this computer, or cannot be read" >&2
        exit 1
    }
done
# The report comes last: where it is, the contents of the packages were accepted.
cp "$work/sums" "$out/$sums"
cp "$work/report.md" "$out/report.md"
# A release is uploaded from its source.
rm -rf "$unpacked" "$versions" "$out/results.tsv"
if [ "$mode" = rehearsal ]; then rm -rf "$source"; fi
if [ -n "$flaws" ]; then exit 1; fi
