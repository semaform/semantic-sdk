#!/bin/sh
# Checks that everything here is of the Apache Ossie commit that the crates support.
#
#   sh ossie/verify.sh [CLONE]
#   sh ossie/verify.sh --recordings CLONE
#
# Without a CLONE it checks that all places name the commit of `SPEC_COMMIT`. With one, which
# has to have that commit, it also compares our copies of Ossie's files with it. The contents
# of the files need not be in the clone, since Git's hashes are compared.
#
# With --recordings it also makes the five recorded files again and shows what differs, apart
# from the versions of the tools. This runs Ossie's validator from CLONE, which has to be a full
# clone that you trust. It needs the network, Java 21, and Python with requirements.txt.
set -eu

recordings=
if [ "${1:-}" = --recordings ]; then
    recordings=yes
    shift
fi
case ${1:-} in
    -*) wrong=yes ;;
    *) wrong= ;;
esac
if [ -n "$wrong" ] || [ $# -gt 1 ] || { [ -n "$recordings" ] && [ $# -eq 0 ]; }; then
    echo "usage: verify.sh [CLONE], or verify.sh --recordings CLONE" >&2
    exit 2
fi

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
export LC_ALL=C GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_NO_LAZY_FETCH=1

pin=$(sed -n 's/^pub const SPEC_COMMIT: &str = "\([0-9a-f]*\)";$/\1/p' "$root/crates/semaform-model/src/lib.rs")
if [ "${#pin}" -ne 40 ]; then
    echo "crates/semaform-model/src/lib.rs has no SPEC_COMMIT with 40 digits" >&2
    exit 1
fi
short=$(printf %.7s "$pin")

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
: >"$work/problems"
problem() {
    echo "$*" >>"$work/problems"
}

model=crates/semaform-model/tests
expr=crates/semaform-expr/tests
fixtures="$model/fixtures/ossie-$short $expr/fixtures/ossie-$short"

for folder in $fixtures; do
    parent=${folder%/*}
    found=$(cd "$root/$parent" && find . -name 'ossie-*' -prune | sed 's|^\./||' | sort | tr '\n' ' ')
    [ "$found" = "ossie-$short " ] || problem "$parent has ${found:-nothing }and not only ossie-$short"
done

# These say which commit they are of.
for file in \
    "$model/tools/record_upstream.py" "$expr/tools/record_names.py" "$expr/tools/record_reference.sh" \
    "$model/cases/upstream.json" "$expr/names/upstream.json" "$expr/reference.tsv" \
    "$model/fixtures/ossie-$short/PROVENANCE.md" "$expr/fixtures/ossie-$short/PROVENANCE.md" \
    docs/compatibility.md docs/provenance.md; do
    if [ ! -f "$root/$file" ]; then
        problem "$file is not there"
        continue
    fi
    # Longer ones are hashes of files.
    commits=$(grep -oE '[0-9a-f]{40,}' "$root/$file" | awk 'length == 40' | sort -u | tr '\n' ' ')
    [ "$commits" = "$pin " ] || problem "$file names ${commits:-no commit }and not only $pin"
done
others=$(grep -oE '`[0-9a-f]{7}`' "$root/docs/provenance.md" | tr -d '`' | sort -u | grep -vx "$short" || true)
[ -z "$others" ] || problem "docs/provenance.md names $others and not only $short"

# Reports and releases are about the past.
git -C "$root" grep -noE 'ossie-[0-9a-f]{7}' -- . ':!ossie/reports' ':!CHANGELOG.md' ':!docs/releases' \
    >"$work/paths" || [ $? -eq 1 ]
grep -v ":ossie-$short\$" "$work/paths" | sed "s/\$/ is not the folder of $short/" >>"$work/problems" || true

has_pin=
if [ $# -gt 0 ]; then
    clone=$1
    if ! git -C "$clone" cat-file -e "$pin^{commit}" 2>/dev/null; then
        problem "$clone does not have commit $pin"
    else
        has_pin=yes
        for folder in $fixtures; do
            table=$folder/PROVENANCE.md
            [ -f "$root/$table" ] || continue
            sed -n 's/^| *`\([^`]*\)` *| *`\([^`]*\)` *| *$/\1	\2/p' "$root/$table" >"$work/files"
            # Each file that is there has to be in the table, or nothing would look at it.
            (cd "$root/$folder" && find . -type f ! -path ./PROVENANCE.md | sed 's|^\./||' | sort) |
                while IFS= read -r file; do
                    cut -f 1 "$work/files" | grep -qxF -e "$file" || problem "$table does not say where $file is from"
                done
            while IFS='	' read -r file path; do
                there=$(git -C "$clone" --literal-pathspecs ls-tree "$pin" -- "$path" | awk '$2 == "blob" { print $3 }')
                if [ -z "$there" ]; then
                    problem "$table: Ossie has no $path"
                elif [ ! -f "$root/$folder/$file" ]; then
                    problem "$folder/$file is not there"
                elif [ "$(git -C "$root" hash-object --no-filters "$folder/$file")" != "$there" ]; then
                    problem "$folder/$file differs from Ossie's $path"
                fi
            done <"$work/files"
        done
    fi
fi

# Prints a recording without the versions of the tools. Only these are left out. Their names stay,
# so that a field that is gone is found.
without_versions() {
    case $1 in
        *.json)
            sed -E '/^  "recorded_with": \{$/,/^  \}/ s/^(    "(python|pyyaml|jsonschema|sqlglot|unicode)": )"[^"]+"/\1"any"/' "$2"
            ;;
        */yaml11_scalars.tsv) sed '1s/^# Python .*, PyYAML .*$/# Python, PyYAML/' "$2" ;;
        */reference.tsv) sed 's/^# java: .*/# java:/' "$2" ;;
        *) cat "$2" ;;
    esac
}

# Runs the command after the name of a recorded file, which has to print the same.
record() {
    file=$1
    shift
    if [ ! -f "$root/$file" ]; then
        problem "$file is not there"
        return
    fi
    if ! "$@" >"$work/new" 2>"$work/errors"; then
        [ -s "$work/errors" ] || head -n 5 "$work/new" >"$work/errors"
        problem "$file cannot be recorded again: $(cat "$work/errors")"
        return
    fi
    if ! without_versions "$file" "$root/$file" >"$work/recorded" 2>"$work/errors"; then
        problem "$file cannot be read: $(cat "$work/errors")"
        return
    fi
    without_versions "$file" "$work/new" >"$work/again"
    if ! diff -u "$work/recorded" "$work/again" >"$work/diff"; then
        problem "$file is not what the tool records now:"
        sed 1,2d "$work/diff" >>"$work/problems"
    fi
}

# An address would be downloaded, and its code would run.
if [ -n "$recordings" ] && [ -n "$has_pin" ]; then
    # The tools need a checkout, and CLONE stays as it is.
    ossie=$work/ossie
    if ! python3 -I -B "$here/py/packages.py" 2>"$work/errors"; then
        problem "$(cat "$work/errors")"
    elif ! { git clone -q --no-checkout "$clone" "$ossie" && git -C "$ossie" checkout -q --detach "$pin"; } \
        2>"$work/errors"; then
        problem "$clone cannot be checked out at $pin: $(cat "$work/errors")"
    else
        upstream="$root/$model/tools/record_upstream.py"
        record "$model/fixtures/yaml11_scalars.tsv" python3 -I -B "$upstream" scalars
        record "$model/cases/upstream.json" python3 -I -B "$upstream" verdicts "$ossie"
        record "$expr/names/upstream.json" python3 -I -B "$root/$expr/tools/record_names.py" "$ossie"
        record "$expr/fixtures/functions.txt" \
            python3 -I -B "$root/$expr/tools/list_functions.py" "$ossie/core-spec/expression_language.md"
        record "$expr/reference.tsv" sh "$root/$expr/tools/record_reference.sh" "$ossie"
    fi
fi

if [ -s "$work/problems" ]; then
    cat "$work/problems" >&2
    exit 1
fi
