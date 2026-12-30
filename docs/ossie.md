# The supported version of Apache Ossie

The crates read [Apache Ossie](https://github.com/apache/ossie) as it was at one commit. `SPEC_COMMIT` in
`crates/semaform-model/src/lib.rs` names it, and `SUPPORTED_VERSION` the version of the format. That version is
under development and does not change with every change of the format, so only the commit says what is
supported. This document calls it the pin.

Nothing moves the pin but a pull request that the owner approves. The scripts in `ossie/` give the
facts for that decision. They change nothing here and nothing in Ossie's repository.

## Use only a clone that you trust

`compare.sh`, `moved.sh` and `verify.sh --recordings` **run Python code from the clone of Ossie that you
give them**, as your user. Make the clone yourself from Apache's address, and fetch it yourself.

`compare.sh` and `moved.sh` look at the address of the remote and at its branch `main`. That finds a mistake,
such as a commit of a fork. It proves nothing, because whoever can write to a clone can change both. They give the
code a temporary home and none of your environment variables but `PATH`. That is care, and no sandbox.

`verify.sh --recordings` and the recording tools do neither. They run the code of the pin with your whole environment, so
do not have credentials in it.

## What you need

- a full clone. One made with `--depth` or `--filter` lacks files, and the scripts fetch nothing:

  ```sh
  git clone https://github.com/apache/ossie ~/ossie
  ```

- Python 3.11 or later with exactly the packages in `ossie/requirements.txt`, which are those of our recordings:

  ```sh
  python3 -m venv ~/ossie-venv
  . ~/ossie-venv/bin/activate
  python3 -m pip install -r ossie/requirements.txt
  ```

- Cargo, and for `verify.sh --recordings` also Java 21, `curl` and `shasum`.

All commands run in the root of this repository.

## Comparing

```sh
git -C ~/ossie fetch origin
sh ossie/compare.sh ~/ossie origin/main >~/report.md
```

This compares the pin, called BASE in the report, with a later commit, called COMMIT. If it says that COMMIT does not
come after the pin because both are the same, the pin is up to date, and there is nothing to compare. The status is 0 if there is a report,
whatever it says. The same commits and tools give the same report.

It judges documents and expressions three times: by Ossie's validator at BASE, by the one at COMMIT, and by our
crates as they are in this folder. The documents are our test cases and the models in `examples` and `compliance`
at both commits. The expressions are Ossie's lists of valid and invalid ones at both commits, and our own.

Each input is in one group. The first that fits counts:

| Group | Meaning |
|---|---|
| Not judged | A validator crashed or gave no answer. Nothing is known about this input |
| Agreed | Ossie at COMMIT and our crates say the same |
| New difference | They do not, and the input is new or Ossie said something else at BASE |
| Known difference | They do not, and it was so before. The last section has the reasons that are written down |

Two lists are independent of the groups: where Ossie changed its verdict, and where one of its lists of
expressions contradicts a judge.

**Read the section "Not compared" too.** No script sees that an expression is still accepted and means something
else, as when `DAYOFWEEK` became the ISO number. So a person reads the changes in these four documents, for which the
report has the commands:

- `core-spec/expression_language.md`
- `core-spec/relational_semantics.md`
- `core-spec/spec.md`
- `core-spec/wide_table_semantics.md`

Each change there is held against `crates/semaform-expr/tests/signatures.tsv`, the cases and results in
`crates/semaform-dialect/tests`, and the pages in `crates/semaform-dialect/docs`.

## When to compare and when to move

Compare before every release, and when somebody needs something newer. Move the pin if one of these is true:

- Ossie releases a version.
- A change is needed here.
- Ossie corrected something that we accept or calculate wrongly.

Being behind is no reason by itself. One commit is supported at a time. A commit that a release tag names is better
than one between releases.

## What a move means for our version

Before 1.0:

| Change | Our version |
|---|---|
| A document or expression that was right is refused or means something else, or the version of the format changes | Second number |
| The same problem has another code, or a code means something else | Second number |
| More is accepted, and nothing else changes | Third number |
| Something is refused that the format never allowed | Third number, named in the change log |
| A warning is new or gone, and nothing else changes | Third number, named in the change log |

The change log names the commit for every release. With a move it also says what is now accepted, refused or read
differently.

## Moving the pin

### 1. The record, on `main`

A record has the verdicts of every input before the move. It is made on `main` without changes in the
folder, and written outside of it, because files that are not committed count as changes:

```sh
git switch main
git pull
theirs=$(git -C ~/ossie rev-parse --short=7 origin/main)
ours=$(git rev-parse --short=7 HEAD)
sh ossie/compare.sh ~/ossie "$theirs" --record ~/record.tsv >~/report.md
```

Both go into this repository by a pull request of their own:

```sh
git switch -c "ossie-report-$theirs"
mkdir -p "ossie/reports/$theirs"
mv ~/report.md "ossie/reports/$theirs/$ours.md"
mv ~/record.tsv "ossie/reports/$theirs/$ours.tsv"
```

The owner decides about the move with the report. A report that no decision rests on is not kept.

If `semaform-model`, `semaform-expr`, `ossie/judge`, the root `Cargo.toml` or `Cargo.lock` changes on `main` before the
move is merged, the record is out of date, and a new one is needed.

### 2. The move, on a branch

Start the branch from `main` after the record is merged.

1. Rename both folders `tests/fixtures/ossie-…` with `git mv`. Copy the files that each `PROVENANCE.md` lists again, add new
   examples, and bring `examples.txt` in line with them. `LICENSE` and `NOTICE` can have changed too.
2. Change `SPEC_COMMIT` and each place that `sh ossie/verify.sh ~/ossie` then names. If the format has a new version, also
   `SUPPORTED_VERSION`, the readmes and their examples, and our test documents. `git grep -F` finds the old one. Leave
   `ossie/reports`, `docs/releases` and old entries of the change log as they are, since they are about the past.
3. Make the recordings again, from a second clone, so that yours stays as it is. Read what changed in each, not only
   whether the tests pass. Go on only if the first two lines work:

   ```sh
   work=$(mktemp -d)
   git clone --no-checkout ~/ossie "$work/ossie" && git -C "$work/ossie" checkout --detach "$theirs"
   model=crates/semaform-model/tests
   expr=crates/semaform-expr/tests
   python3 -I -B $model/tools/record_upstream.py scalars >"$work/new" && cp "$work/new" $model/fixtures/yaml11_scalars.tsv
   python3 -I -B $model/tools/record_upstream.py verdicts "$work/ossie" >"$work/new" && cp "$work/new" $model/cases/upstream.json
   python3 -I -B $expr/tools/record_names.py "$work/ossie" >"$work/new" && cp "$work/new" $expr/names/upstream.json
   python3 -I -B $expr/tools/list_functions.py "$work/ossie/core-spec/expression_language.md" >"$work/new" &&
       cp "$work/new" $expr/fixtures/functions.txt
   sh $expr/tools/record_reference.sh "$work/ossie" >"$work/new" && cp "$work/new" $expr/reference.tsv
   rm -rf "$work"
   ```

4. Read the changes in the four documents above. Bring `signatures.tsv` and the dialects in line.
5. Run the tests. `schema_parity` shows where the loader and the new schema do not agree. Change the loader, or write
   down why it differs.
6. Run the checks:

   ```sh
   sh ossie/verify.sh --recordings ~/ossie
   sh release/check.sh --allow-dirty
   sh ossie/moved.sh ~/ossie "ossie/reports/$theirs/$ours.tsv" --draft
   ```

   Write the reasons, as described below.

7. Write the change log, `docs/provenance.md` and `docs/compatibility.md`, and choose our version by the table above.

8. Commit, and make the last check with what is on `main` by then:

   ```sh
   git fetch origin
   sh ossie/moved.sh ~/ossie "ossie/reports/$theirs/$ours.tsv"
   ```

   The status has to be 0. If it says that something changed since the record was made, a new record is needed.

If a move does not work out, drop the branch.

### 3. The reasons

`moved.sh` judges the inputs of the record again, exactly as they were, also those that the move changed or removed.
`--draft` writes what it found beside the record, in a file that ends with `.reasons.tsv`. Without `--draft` it
passes only if each finding has a reason there:

| Finding | Meaning |
|---|---|
| `now refused` | We accepted it. A break for callers, also if Ossie refuses it now too |
| `now accepted` | We refused it |
| `other diagnostics` | Refused before and now, with other codes or another number of them. Another code for the same problem is a break |
| `warning added`, `warning gone` | No break. The change log names it |
| `warning replaced` | A break if it is another code for the same problem |
| `coverage lost, ours`, `coverage lost, Ossie` | There was a verdict, and now there is none |
| `never judged` | There was no verdict before, so nobody knows what the move did |
| `Ossie differs` | The validator says something else at the same commit. The tools must have changed |
| `not followed` | A new difference of the record that is still there |

The lines of the draft end with a tab. Write the name of a reason after it, and at the end of the file a line for each reason: the word
`reason`, its name and one sentence, with tabs between them:

```text
finding	expression	sql	9f2c…	now refused	accepted	refused [["EXP001","error",1]]	frame
reason	frame	Ossie's grammar never allowed this window frame.
```

Many findings can have the same reason, but each is listed. One more input with the same code is a finding without
a line, and fails. So does a line that is not found any more, and a reason that is not used. **The reasons are what
the owner reads to approve the move.** `now refused` means the second number of our version, unless the reason is that the format never allowed it.

`moved.sh` runs on the branch, before the merge, and refuses a record that is not the same in `origin/main`. It does not see that an
accepted expression is read differently. The changes in `reference.tsv`, the tests of types and the cases of the dialects show that.

If COMMIT needs newer packages than `ossie/requirements.txt` has, the scripts stop. Then change that file first, make the
recordings again at the present pin, and merge that. After it, start with a new record.

## Checking the copies

```sh
sh ossie/verify.sh
sh ossie/verify.sh ~/ossie
sh ossie/verify.sh --recordings ~/ossie
```

The first looks at the places that have to name the pin: the recording tools and what they wrote, both `PROVENANCE.md`,
`docs/compatibility.md` and `docs/provenance.md`. It also finds each path to a folder `ossie-…` of another commit. The second also compares our copies of Ossie's files with the
pin, byte for byte. CI runs both, and no code from Ossie. The third also makes the five recordings again. Run it
when the pin, a tool or `ossie/requirements.txt` changes.

`sh ossie/tests.sh` tests these scripts, with small repositories that it makes itself.
