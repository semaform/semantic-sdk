#!/bin/sh
# Says what crates.io has of a release. It only reads, and needs no account.
#
#   sh release/published.sh VERSION SHA256SUMS
#
# SHA256SUMS is the file with the approved checksums. For each crate, in the order in which they are
# uploaded, one line has the crate and its state:
#
#   absent     not public, or not visible yet
#   same       public, with the approved checksum
#   withdrawn  the same, but withdrawn with `cargo yank`
#   different  public, with another checksum
#   unknown    the index could not be read
#
# It ends with 0 if all are `same`, 1 for `different`, 4 for `withdrawn`, 2 for `unknown` or wrong
# arguments, and otherwise 3. docs/releasing.md says what to do.
#
# SEMAFORM_INDEX replaces the address of the index in tests.
set -eu

here=$(cd "$(dirname "$0")" && pwd -P)
. "$here/lib.sh"
# 1 would mean another checksum.
(need_commands curl jq) || exit 2

refuse() {
    echo "$1" >&2
    exit 2
}

test $# -eq 2 || refuse "usage: sh release/published.sh VERSION SHA256SUMS"
version=$1 sums=$2
printf '%s\n' "$version" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+$' || refuse "'$version' is not a version"
test "$(basename "$sums")" = SHA256SUMS || refuse "$sums is not a file SHA256SUMS of a release"
test -r "$sums" || refuse "cannot read $sums"
if grep -q REHEARSAL "$sums"; then refuse "$sums is from a rehearsal"; fi
test -z "${SEMAFORM_CRATES:-}" || refuse "this does not take SEMAFORM_CRATES"
crates=$(approved) || exit 2
index=${SEMAFORM_INDEX:-https://index.crates.io}

# The checksum of a crate in the file. There has to be exactly one.
approved_sum() {
    awk -v file="packages/$1-$version.crate" '
        $2 == file && $1 ~ /^[0-9a-f]+$/ && length($1) == 64 { sum = $1; count++ }
        END { if (count != 1) exit 1; print sum }' "$sums"
}
for crate in $crates; do
    approved_sum "$crate" >/dev/null || refuse "$sums does not have one checksum for $crate $version"
    test "${#crate}" -ge 4 || refuse "the name $crate is too short for this script"
done

test "$(grep -c . "$sums")" -eq "$(printf '%s\n' "$crates" | wc -l)" ||
    refuse "$sums has more than the crates of release/crates.txt"

work=$(mktemp -d "${TMPDIR:-/tmp}/semaform.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM HUP

state_of() {
    place=$(printf '%s' "$1" | sed 's|^\(..\)\(..\).*|\1/\2/&|')
    code=$(curl -sS --max-time 30 -H 'Cache-Control: no-cache' -o "$work/answer" -w '%{http_code}' \
        "$index/$place") || code=none
    case $code in
        404)
            echo absent
            return
            ;;
        200) ;;
        *)
            echo "$index/$place: answer $code" >&2
            echo unknown
            return
            ;;
    esac
    # Each line of the answer is a version. An answer of another form says nothing.
    jq -rse --arg name "$1" --arg version "$version" --arg sum "$(approved_sum "$1")" '
        if length == 0 or any(.[]; (type != "object") or .name != $name
            or (.vers | type != "string" or (test("^[0-9]+[.][0-9]+[.][0-9]+(-[0-9A-Za-z-]+([.][0-9A-Za-z-]+)*)?([+][0-9A-Za-z-]+([.][0-9A-Za-z-]+)*)?$") | not))
            or (.cksum | type != "string" or (test("^[0-9a-f]{64}$") | not))
            or (.yanked | type) != "boolean") then error("form") else . end
        | map(select(.vers | sub("[+].*$"; "") == $version))
        | if length == 0 then "absent"
          elif any(.[]; .cksum != $sum) then "different"
          elif any(.[]; .yanked) then "withdrawn"
          else "same" end' "$work/answer" 2>/dev/null || {
        echo "$index/$place: the answer cannot be read" >&2
        echo unknown
    }
}

for crate in $crates; do
    printf '%s\t%s\n' "$crate" "$(state_of "$crate")"
done >"$work/states"
cat "$work/states"

has() {
    grep -q "	$1\$" "$work/states"
}
if has different; then
    echo "Stop. Upload nothing more." >&2
    exit 1
elif has withdrawn; then
    echo "Stop. The owner has to decide." >&2
    exit 4
elif has unknown; then
    echo "Ask again. This does not say that a crate is absent." >&2
    exit 2
elif has absent; then
    exit 3
fi
