# Shared by the scripts in this folder. They set `here` to this folder before.

# need_commands NAME...: says what is missing, since later messages would not name the reason.
need_commands() {
    for each in "$@"; do
        command -v "$each" >/dev/null || {
            echo "$each is missing. Install it first" >&2
            exit 1
        }
    done
}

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
    # All folders with those above them. A linked one would lead out of the working tree.
    awk -F / '{ path = ""; for (i = 1; i < NF; i++) { path = path $i; if (!seen[path]++) print path; path = path "/" } }' \
        "$2.files" | while IFS= read -r folder; do
        if [ -L "$1/$folder" ]; then
            echo "$folder is a link, which is not copied" >&2
            exit 1
        fi
    done || return 1
    sed -n 's|/[^/]*$||p' "$2.files" | sort -u | (cd "$2" && tr '\n' '\0' | xargs -0 mkdir -p)
    # Not with tar, which changes letters with accents on macOS.
    while IFS= read -r file; do
        if [ -L "$1/$file" ]; then
            echo "$file is a link, which is not copied" >&2
            return 1
        fi
        if [ -f "$1/$file" ]; then cp -p "$1/$file" "$2/$file"; fi
    done <"$2.files"
    rm "$2.files"
}

# The SHA-256 checksum of a file.
checksum() {
    if command -v sha256sum >/dev/null; then
        sum=$(sha256sum <"$1") || return 1
    else
        sum=$(shasum -a 256 <"$1") || return 1
    fi
    sum=${sum%% *}
    test "${#sum}" -eq 64 || return 1
    echo "$sum"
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
    # On a full disk the lines below fail too, and the folder still has to go.
    set +e
    free=$(df -Pk "$work" | awk 'END { print int($4 / 1024) }')
    if [ -n "$step" ]; then result failed "a command failed, see above"; fi
    if [ -s "$results" ]; then
        printf '%s\n' "$steps" | while IFS= read -r each; do
            grep -q "^$each	" "$results" ||
                printf '%s\tNOT RUN\tan earlier step failed\n' "$each" >>"$results"
        done
        echo
        awk -F '\t' '{ printf "%-34s %-8s %s\n", $1, $2, $3 }' "$results"
    fi
    rm -rf "$work"
    # A full disk is easy to miss, because it is no longer full now.
    if [ "$finished" -ne 0 ]; then echo "$(basename "$0"): $free MB were free" >&2; fi
    exit "$finished"
}

# Makes the temporary folder `work`, which is removed at the end, also after an interrupt.
work_folder() {
    # Without a template, macOS does not use TMPDIR.
    work=$(mktemp -d "${TMPDIR:-/tmp}/semaform.XXXXXX")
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
    # Only for debugging and for building again. They take several gigabytes, more than a small
    # computer may have.
    export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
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

# The version of CRATE that is being checked. `versions` is a file with a crate and its version on
# each line, and `unpacked` the folder with all packages.
candidate() {
    awk -F '\t' -v name="$1" '$1 == name { print $2; found = 1 } END { exit !found }' "$versions"
}

# overrides FOLDER CRATE...: makes Cargo take the crates from their packages in this folder. This
# is a file, because some tools start Cargo themselves and would not pass arguments on.
overrides() {
    folder=$1
    shift
    mkdir -p "$folder/.cargo"
    {
        echo '[patch.crates-io]'
        for each in "$@"; do
            path=$(printf '%s' "$unpacked/$each-$(candidate "$each")" | sed 's/[\\"]/\\&/g')
            printf '%s = { path = "%s" }\n' "$each" "$path"
        done
    } >"$folder/.cargo/config.toml"
}

# copy_consumer FOLDER: copies the outside program there. It takes the crates from the packages.
copy_consumer() {
    cp -R "$source/release/consumer" "$1"
    overrides "$1" $crates
}

# same_source FOLDER CRATE...: the approved crates that a build in the folder uses are all there
# once, in the version being checked and from their packages. The named ones have to be there.
same_source() {
    folder=$1
    shift
    (cd "$folder" && cargo metadata --format-version 1) >"$work/graph.json" || return 1
    wrong=
    for each in $(cut -f 1 "$versions"); do
        jq -r --arg name "$each" '.packages[] | select(.name == $name)
            | "\(.version) from \(.source // .manifest_path)"' "$work/graph.json" >"$work/found"
        version=$(candidate "$each")
        case $(wc -l <"$work/found" | tr -d ' ') in
            0)
                for needed in "$@"; do
                    if [ "$needed" = "$each" ]; then
                        echo "$each is not used" >&2
                        wrong=yes
                    fi
                done
                ;;
            1)
                read -r found <"$work/found"
                if [ "$found" != "$version from $unpacked/$each-$version/Cargo.toml" ] &&
                    [ "$found" != "$version from $(cd "$folder" && pwd -P)/Cargo.toml" ]; then
                    echo "$each is $found, and not the package of $version" >&2
                    wrong=yes
                fi
                ;;
            *)
                echo "$each is used more than once:" >&2
                cat "$work/found" >&2
                wrong=yes
                ;;
        esac
    done
    test -z "$wrong"
}

# inventory FOLDER CRATE [ARGUMENT...]: lists all tests as target, name, and `ignored` or `-`.
inventory() {
    folder=$1 crate=$2
    shift 2
    (cd "$folder" && cargo test "$@" --no-run --message-format=json --target-dir "$build") \
        >"$work/messages" || return 1
    jq -r 'select(.executable and .profile.test) | .target as $t
        | [(if $t.kind[0] == "test" then "test/" + $t.name else "lib" end), .executable]
        | @tsv' "$work/messages" >"$work/programs" || return 1
    : >"$work/tests.all"
    while IFS='	' read -r target program; do
        for only in "" --ignored; do
            "$program" --list --format terse $only >"$work/list" || return 1
            sed -n "s/: test\$//p" "$work/list" |
                awk -v target="$target" -v only="$only" '{ print target "\t" $0 "\t" (only ? "ignored" : "-") }'
        done >>"$work/tests.all"
    done <"$work/programs"
    for only in "" --ignored; do
        (cd "$folder" && cargo test --doc "$@" --target-dir "$build" -- --list --format terse $only) \
            >"$work/list" || return 1
        sed -n "s/: test\$//p" "$work/list" | sed "s|^crates/$crate/||" |
            awk -v only="$only" '{ print "doc\t" $0 "\t" (only ? "ignored" : "-") }' >>"$work/tests.all"
    done
    # An ignored test is in both lists. It is kept once, as ignored.
    awk -F '\t' -v OFS='\t' '{ key = $1 OFS $2; if (!(key in state) || $3 == "ignored") state[key] = $3 }
        END { for (key in state) print key, state[key] }' "$work/tests.all" | LC_ALL=C sort
}

# account_for_tests CRATE WORKSPACE PACKAGE LIST: prints each test that is in the workspace and not
# in the package, or that is ignored, and that the list does not explain, and each wrong entry.
account_for_tests() {
    test -r "$4" || {
        echo "cannot read $4" >&2
        return 1
    }
    awk -F '\t' -v crate="$1" '
        function told(key) { return crate " " substr(key, 1, index(key, FS) - 1) " " substr(key, index(key, FS) + 1) }
        FILENAME == ARGV[1] { workspace[$1 FS $2] = 1; next }
        FILENAME == ARGV[2] { package[$1 FS $2] = $3; next }
        /^#/ || /^[ \t]*$/ { next }
        {
            count = split($0, cell, / [|] /)
            if (count != 5 || cell[5] == "") { print "not-run.txt has a wrong line: " $0; next }
            if (cell[1] == crate) { kind[cell[2] FS cell[3]] = cell[4]; target[cell[2] FS cell[3]] = cell[2] }
        }
        END {
            for (key in workspace) if (!(key in package) && kind[key] != "left out")
                print told(key) " is not in the package"
            for (key in package) {
                if (!(key in workspace)) print told(key) " is only in the package"
                if (package[key] == "ignored" && kind[key] != "ignored" && kind[key] !~ /^started by /)
                    print told(key) " is ignored"
            }
            for (key in target) {
                if (kind[key] == "left out") {
                    if (!(key in workspace) || key in package) print told(key) " is not left out"
                } else if (kind[key] == "ignored" || kind[key] ~ /^started by /) {
                    if (package[key] != "ignored") print told(key) " is not ignored"
                    starter = target[key] FS substr(kind[key], 12)
                    if (kind[key] != "ignored" && package[starter] != "-")
                        print told(key) " cannot be " kind[key]
                } else print told(key) " has the unknown kind " kind[key]
            }
        }' "$2" "$3" "$4" >"$work/unexplained" || return 1
    LC_ALL=C sort "$work/unexplained"
}

# The tests of the checked crates that do not run in a package, each with the reason.
not_run_tests() {
    awk -F ' [|] ' -v OFS='\t' -v names="$(cut -f 1 "$versions" | tr '\n' ' ')" '
        !/^#/ && index(" " names, " " $1 " ") && ($4 == "left out" || $4 == "ignored") { print $1 " " $3, $5 }' \
        "$here/not-run.txt"
}

# A lock file without the lines that say where the approved crates come from.
without_sources() {
    awk -v names="$(cut -f 1 "$versions" | tr '\n' ' ')" '
        /^name = / { ours = index(" " names, " " substr($3, 2, length($3) - 2) " ") }
        ours && /^(source|checksum) = / { next }
        { print }' "$1"
}
