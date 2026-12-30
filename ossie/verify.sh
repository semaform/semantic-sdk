#!/bin/sh
# Checks that everything here is of the Apache Ossie commit that the crates support.
#
#   sh ossie/verify.sh [CLONE]
#
# Without a CLONE it checks that all places name the commit of `SPEC_COMMIT`. With one, which
# has to have that commit, it also compares our copies of Ossie's files with it. The contents
# of the files need not be in the clone, since Git's hashes are compared.
set -eu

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

if [ $# -gt 0 ]; then
    clone=$1
    if ! git -C "$clone" cat-file -e "$pin^{commit}" 2>/dev/null; then
        problem "$clone does not have commit $pin"
    else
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

if [ -s "$work/problems" ]; then
    cat "$work/problems" >&2
    exit 1
fi
