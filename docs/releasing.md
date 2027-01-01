# How to release the crates

Nobody but the owner decides about a release. `main` never allows publishing, and CI has no step
that publishes and no token for crates.io. The commands that upload are run by a person.

## Before the first release

- [ ] **Open: this repository is not public.** The packages link to it. The owner sets the date.
- [x] The owner has decided that the quotes from Snowflake and Databricks stay, see `docs/provenance.md`.
- [x] A test message to <security@semaform.dev> has arrived (2026-12-31).
- [x] The GitHub account `msmullins`, which will own the crates, has a verified mail address on crates.io.
      A team that can publish but cannot change owners can be added later with `cargo owner --add`.

## What you need

The tools with the versions in `release/tools.txt`, `jq`, a C compiler, and the lowest Rust version. The scripts say what
is missing and how to install it. Also a file with words that must not appear in a package, one on
each line. Keep it outside the repository, since it is itself private.

All commands run in the root of this repository, in one terminal, with:

```sh
version=0.1.0
export SEMAFORM_PRIVATE_WORDS=/path/to/words
```

## 1. Version and change log

First compare the supported commit of Apache Ossie with the present one, as [ossie.md](ossie.md) says, and make the
recordings again with `sh ossie/verify.sh --recordings ~/ossie`. The owner decides by the report whether this release
waits for a move to a later commit. If it does, that is a pull request of its own. There is no report if Ossie has
no later commit.

Then, like any other change, by a pull request:

1. `version` in the root `Cargo.toml`.
2. The versions of the crates that `crates/semaform-expr/Cargo.toml` and `crates/semaform-dialect/Cargo.toml` need.
3. The four versions in `release/consumer/Cargo.toml`.
4. `cargo metadata --format-version 1 >/dev/null`, which changes `Cargo.lock`.
5. `sh release/check.sh --update-consumer-lock --allow-dirty`.
6. The entry in `CHANGELOG.md`, with the supported version of Apache Ossie.

`docs/compatibility.md` says which number to raise. The first release has 0.1.0, which is already there.

## 2. The candidate

The owner agrees that one is prepared. It is one commit on top of `main` that changes one line:

```sh
git fetch --tags origin
git switch -c "release/$version" origin/main
sed 's/^publish = false$/publish = ["crates-io"]/' Cargo.toml >Cargo.toml.new
mv Cargo.toml.new Cargo.toml
git diff
git commit -a -m "Allow publishing $version"
commit=$(git rev-parse HEAD)
```

`git diff` has to show that line in `[workspace.package]` and nothing else. The branch is never merged.

## 3. The evidence

```sh
evidence=$HOME/semaform-release-$version
sh release/evidence.sh --release "$commit" --out "$evidence"
```

It checks exactly this commit and changes nothing in it. Read `report.md`. A line with `NOT RUN` is not a pass.
Keep the folder: the upload uses `source/` in it.

## 4. The approval

Copy `docs/releases/TEMPLATE.md` to `docs/releases/VERSION.md` and fill in the first part. The owner approves the
commit and the checksums, or does not. Another commit needs another approval. The file reaches `main`
by a pull request.

## 5. The tag

The packages contain the commit, so it has to stay findable, also if the release is not completed:

```sh
git tag "v$version" "$commit"
git push origin "v$version"
```

## 6. The upload

By a person, on the same machine and with the same Cargo. `cargo login` comes first, with a token that
can only publish these crates and expires soon. `cargo logout` comes last.

One crate after the other, in the order of `release/crates.txt`. Copy the steps one by one, and go on only after
reading what each says.

```sh
crate=semaform-model
```

**1.** It has to say `absent` for this crate, and `same` for all before it:

```sh
sh release/published.sh "$version" "$evidence/SHA256SUMS"
```

**2.** It has to end with `This is the approved archive`. If it does not, stop:

```sh
rm -rf "$evidence/dry"
(cd "$evidence/source" && cargo publish --dry-run --locked -p "$crate" --target-dir "$evidence/dry") &&
    cmp "$evidence/dry/package/tmp-crate/$crate-$version.crate" "$evidence/packages/$crate-$version.crate" &&
    (cd "$evidence" && grep "  packages/$crate-$version.crate\$" SHA256SUMS | shasum -a 256 -c -) &&
    echo "This is the approved archive"
```

**3.** The upload. It cannot be undone:

```sh
(cd "$evidence/source" && cargo publish --locked -p "$crate")
```

**4.** It has to say `same` for this crate. Only then comes the next one:

```sh
sh release/published.sh "$version" "$evidence/SHA256SUMS"
```

The dry run of a crate works only when those that it needs are public, because it takes them from
crates.io. `semaform-expr` needs `semaform-model`, and `semaform-dialect` needs both. So a rehearsal can go no further than the dry run of the first crate.

### What remains uncertain

`cargo publish` makes the archive once more. The dry run right before it uses the same code and files and gave
the same archive when this was tried. A difference is unlikely, but would be found only in step 4,
when the version is public. Each approval names this.

## 7. The record

Fill in the second part of `docs/releases/VERSION.md`, with the state `complete` if `published.sh` says `same` for all.
The next release is compared with this one because of the word `public` in its table.

## When an upload does not go to plan

What counts is what crates.io has, not what Cargo said. Cargo can report a timeout after the upload has worked. Ask with
`published.sh`:

| State | Meaning | What to do |
|---|---|---|
| `absent` | Not public, or not visible yet | Wait some minutes and ask again. If it is still absent, go on with this crate at step 1 above. If the first upload did work, crates.io refuses a second one |
| `same` | Public, with the approved checksum | Go on with the next crate |
| `withdrawn` | The same, but withdrawn with `cargo yank` | Stop. The owner finds out why, and takes that back or ends this release |
| `different` | Public, with another checksum | Stop. Upload nothing more |
| `unknown` | The index could not be read | Ask again. It never counts as `absent` |

**An interrupted release** goes on if no crate is `withdrawn`, `different` or `unknown`: from the first one that
is `absent`, with the same commit and approval. On another machine, make the clone with
`git clone --no-checkout` and `git checkout --detach COMMIT`. The dry run there has to give the approved checksum. If it does
not, the release cannot be completed.

**After `different`,** download the public archive and compare it with the approved one, file by file. The owner decides whether
to withdraw it with `cargo yank`, which stops new uses and deletes nothing. The record says `different` for this crate. The next
evidence then does not compare it with the tag, which is not what users got, but says that somebody has to compare it with
the public archive. The release ends there. The
crates that need this one could not go out as approved anyway, because their packages contain its checksum.

**If a release cannot be completed, or needs a change,** its version is not used again:

1. The record gets the state `incomplete`, with what is public and which version replaces it. The tag stays.
2. The crates that are public stay, if they work by themselves. That is so because none goes out before those
   that it needs. If one is faulty, the owner has it withdrawn.
3. All crates get the next version, also those that did not change, with a new candidate, new evidence and a new
   approval.
