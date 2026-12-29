# Shared by the scripts in this folder. They set `here` to this folder before.

# The approved crates in their order.
approved() {
    sed -e 's/#.*//' -e 's/[[:space:]]//g' -e '/^$/d' "${SEMAFORM_CRATES:-$here/crates.txt}"
}

# Allows publishing in the workspace FOLDER. A release candidate has the same single change.
allow_publishing() {
    awk '
        /^\[/ { package = ($0 == "[workspace.package]") }
        package && $0 == "publish = false" { $0 = "publish = [\"crates-io\"]"; changed++ }
        { print }
        END { exit changed != 1 }
    ' "$1/Cargo.toml" >"$1/Cargo.toml.new" || {
        rm -f "$1/Cargo.toml.new"
        echo "$1/Cargo.toml does not have one line \`publish = false\` in [workspace.package]" >&2
        return 1
    }
    mv "$1/Cargo.toml.new" "$1/Cargo.toml"
}
