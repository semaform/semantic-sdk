# Shared by the scripts in this folder. They set `here` to this folder before.

# The approved crates in their order. Write `crates=$(approved)`, so that a failure is noticed.
approved() {
    file=${SEMAFORM_CRATES:-$here/crates.txt}
    test -r "$file" || {
        echo "cannot read $file" >&2
        return 1
    }
    sed -e 's/#.*//' -e 's/[[:space:]]//g' -e '/^$/d' "$file" | grep . || {
        echo "$file names no crate" >&2
        return 1
    }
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

# Copies the files of the working tree FROM that Git knows or would add into the folder TO.
copy_files() {
    git -C "$1" -c core.quotePath=false ls-files -co --exclude-standard >"$2.files"
    if grep '^"' "$2.files" >&2; then
        rm "$2.files"
        echo "names with line breaks, tabs or quotes cannot be copied" >&2
        return 1
    fi
    sed -n 's|/[^/]*$||p' "$2.files" | sort -u | (cd "$2" && tr '\n' '\0' | xargs -0 mkdir -p)
    # Not with tar, which changes letters with accents on macOS.
    while IFS= read -r file; do
        if [ -f "$1/$file" ]; then cp -p "$1/$file" "$2/$file"; fi
    done <"$2.files"
    rm "$2.files"
}

# The version of CRATE in the workspace FOLDER.
version_of() {
    (cd "$1" && cargo metadata --no-deps --locked --format-version 1) |
        jq -er --arg name "$2" '.packages[] | select(.name == $name) | .version'
}

# Results. A script sets `steps` to all its steps, one per line, and `results` to a file. It calls
# `begin STEP`, and then `pass`, `not_run REASON` or `die REASON`. Nothing else writes the file, so
# a step without a result can only be shown as one that did not run.
step=

begin() {
    step=$1
    echo "== $step" >&2
}

result() {
    printf '%s\t%s\t%s\n' "$step" "$1" "${2:-}" >>"$results"
    step=
}

pass() {
    result passed "${1:-}"
}

not_run() {
    result "NOT RUN" "$1"
}

die() {
    echo "$*" >&2
    if [ -n "$step" ]; then result failed "$(printf '%s' "$1" | head -n 1)"; fi
    exit 1
}

# Prints all results, and adds the steps that were not reached. For the end of a script.
finish() {
    finished=$?
    trap - EXIT
    if [ -n "$step" ]; then result failed "a command failed, see above"; fi
    if [ -s "$results" ]; then
        printf '%s\n' "$steps" | while IFS= read -r each; do
            grep -q "^$each	" "$results" ||
                printf '%s\tNOT RUN\tan earlier step failed\n' "$each" >>"$results"
        done
        echo
        awk -F '\t' '{ printf "%-16s %-8s %s\n", $1, $2, $3 }' "$results"
    fi
    rm -rf "$work"
    exit "$finished"
}

# Makes the temporary folder `work`, which is removed at the end, also after an interrupt.
work_folder() {
    work=$(mktemp -d)
    work=$(cd "$work" && pwd -P)
    trap finish EXIT
    trap 'exit 130' INT TERM HUP
}

# Takes the caller's settings of Cargo, Rust and Git out of the environment. Downloaded crates are
# shared with the caller, but no configuration and no credentials.
clean_env() {
    for name in $(env | sed -nE 's/^(CARGO_[A-Z0-9_]*|RUST[A-Z]*FLAGS|RUSTC[A-Z_]*|GIT_[A-Z_]*)=.*/\1/p'); do
        case $name in
            CARGO_HOME | CARGO_HTTP_* | CARGO_NET_* | CARGO_TERM_*) ;;
            *) unset "$name" ;;
        esac
    done
    callers=${CARGO_HOME:-$HOME/.cargo}
    mkdir -p "$callers/registry" "$work/cargo-home"
    # The lock is shared too, so that nobody else changes the downloaded crates meanwhile.
    test -e "$callers/.package-cache" || : >"$callers/.package-cache"
    ln -s "$callers/registry" "$callers/.package-cache" "$work/cargo-home/"
    export CARGO_HOME="$work/cargo-home"
    export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
}

# Cargo reads the configuration of all folders above, which would change what is checked.
no_configuration_above() {
    above=$1
    while :; do
        for file in "$above/.cargo/config.toml" "$above/.cargo/config"; do
            if [ -e "$file" ]; then
                echo "$file would change the result. Choose a folder elsewhere" >&2
                return 1
            fi
        done
        test "$above" != / || return 0
        above=$(dirname "$above")
    done
}
