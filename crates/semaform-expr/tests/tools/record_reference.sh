#!/bin/sh
# Records what the reference parser makes of our test expressions.
#
#   record_reference.sh OSSIE_CHECKOUT > ../reference.tsv
#
# Needs Java 21 or later, curl and shasum. OSSIE_CHECKOUT is a clone of
# https://github.com/apache/ossie at the commit below. With --stdin after it, this reads
# expressions from standard input instead, one per line.
set -eu

commit=f04ba81e3ba6ada74d7f19208af8709bedb10252
antlr=4.13.2
antlr_sha256=eae2dfa119a64327444672aff63e9ec35a20180dc5b8090b7a6ab85125df4d76

ossie=${1:?"usage: record_reference.sh OSSIE_CHECKOUT [--stdin]"}
here=$(cd "$(dirname "$0")" && pwd)
fixtures=$here/../fixtures/ossie-f04ba81
found=$(git -C "$ossie" rev-parse HEAD)
if [ "$found" != "$commit" ]; then
    echo "$ossie is at $found, not at $commit" >&2
    exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# From the commit, so that a changed file in the checkout does not matter.
git -C "$ossie" show "$commit:core-spec/grammar/OssieExpression.g4" > "$work/OssieExpression.g4"
curl -fsSL -o "$work/antlr.jar" "https://repo1.maven.org/maven2/org/antlr/antlr4/$antlr/antlr4-$antlr-complete.jar"
echo "$antlr_sha256  $work/antlr.jar" | shasum -a 256 -c - >&2
java -jar "$work/antlr.jar" -no-listener -o "$work" "$work/OssieExpression.g4"
cp "$here/Reference.java" "$work/"
javac -encoding UTF-8 -cp "$work/antlr.jar" -d "$work/classes" "$work"/*.java

reference() {
    java -Xss64m -cp "$work/antlr.jar:$work/classes" Reference "$@"
}
if [ "${2:-}" = --stdin ]; then
    reference
    exit
fi
echo "# What the reference parser makes of each expression. Recorded by tools/record_reference.sh."
echo "# ossie: $commit"
echo "# grammar sha256: $(shasum -a 256 < "$work/OssieExpression.g4" | cut -d ' ' -f 1)"
echo "# antlr: $antlr, sha256 $antlr_sha256"
echo "# java: $(java -XshowSettings:properties -version 2>&1 | sed -n 's/^ *java.version = //p')"
echo "# mutations: version 2, seed 7"
reference "$fixtures/valid.txt" "$fixtures/invalid.txt" \
    "$here/examples.txt" "$here/edge_cases.txt"
