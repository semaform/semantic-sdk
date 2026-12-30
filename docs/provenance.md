# Where the files in our packages come from

This lists each file of a published crate that is not Rust source, a manifest, a readme or our own
licence. `release/check.sh` reads the tables and fails if a package has a file that they do not
name.

Looked through on 28 December 2026, by reading each file and the program that made it, and the
history of this repository. It is a record of what was found. It is not legal advice.

**Our own work.** All Rust source was written for this project. The owner of the project confirmed
on 28 December 2026 that they hold the rights in it. No code was copied from elsewhere.

**Apache Ossie.** Both `ossie-f04ba81` folders are unmodified copies from
<https://github.com/apache/ossie> at commit `f04ba81e3ba6ada74d7f19208af8709bedb10252`, under the
Apache License 2.0. They have that project's `LICENSE` and `NOTICE`, and a `PROVENANCE.md` that names each
file. They are used only by tests. `ossie/verify.sh` compares them with that commit, and [ossie.md](ossie.md) says how
they are brought to another one.

## semaform-model

| Files | Origin | Version | Licence | Decision |
|---|---|---|---|---|
| `src/decode/full.json` | Written for our tests | | Ours | Include |
| `tests/cases/upstream.json` | What Ossie's validator says about our cases, recorded by `tests/tools/record_upstream.py` | Ossie at `f04ba81`. The file names Python and its packages | Ours. It has our file names, and the verdicts as facts | Include |
| `tests/cases/*.json`, `tests/cases/*.yaml` | Written for our tests | | Ours | Include |
| `tests/fixtures/yaml11_scalars.tsv` | The types that PyYAML gives to our list of values, recorded by the same program | Python 3.11.5, PyYAML 6.0.5 | Ours. It has none of PyYAML's code or text | Include |
| `tests/fixtures/ossie-f04ba81/*` | Apache Ossie | `f04ba81` | Apache-2.0 | Include with `LICENSE` and `NOTICE` |
| `tests/tools/record_upstream.py` | Written for our tests. It calls Ossie's validator and has none of its code | | Ours | Include |

## semaform-expr

| Files | Origin | Version | Licence | Decision |
|---|---|---|---|---|
| `tests/reference.tsv` | What a parser makes of the expressions in the folders below. ANTLR generated it from Ossie's grammar. Recorded by `tests/tools/record_reference.sh` | Ossie at `f04ba81`, ANTLR 4.13.2, Java 21.0.13.1 | Has expressions from Ossie, Apache-2.0. It has neither the grammar nor code of ANTLR | Include |
| `tests/signatures.tsv` | Written by hand from Ossie's `core-spec/expression_language.md`: what each function takes and gives, in a notation of our own | `f04ba81` | Names and facts from Ossie, Apache-2.0 | Include |
| `tests/fixtures/functions.txt` | The names of functions in the tables of the same document, listed by `tests/tools/list_functions.py` | `f04ba81` | Names from Ossie, Apache-2.0 | Include |
| `tests/names/upstream.json` | What Ossie's validator says about our documents, recorded by `tests/tools/record_names.py` | Ossie at `f04ba81`. The file names Python and its packages | Ours, as for `semaform-model` | Include |
| `tests/names/*.yaml` | Written for our tests | | Ours | Include |
| `tests/fixtures/ossie-f04ba81/*` | Apache Ossie | `f04ba81` | Apache-2.0 | Include with `LICENSE` and `NOTICE` |
| `tests/tools/examples.txt` | The expressions of the models in `ossie-f04ba81/examples`, one on each line | `f04ba81` | Apache-2.0 | Include |
| `tests/tools/edge_cases.txt` | Written for our tests | | Ours | Include |
| `tests/tools/Reference.java`, `tests/tools/record_reference.sh`, `tests/tools/list_functions.py`, `tests/tools/record_names.py` | Written for our tests. They call ANTLR and Ossie's validator and have none of their code | | Ours | Include |

## semaform-adbc

| Files | Origin | Version | Licence | Decision |
|---|---|---|---|---|
| `tests/fixtures/*.c` | Written for our tests | | Ours | Include |
| `tests/sentinels.proptest-regressions`, `proptest-regressions/redact.txt` | Failures that `proptest` found in our tests. It writes the comment at the top itself | | Ours. The comment is from `proptest`, MIT or Apache-2.0 | Include |

It reads the `dbc.lock` files of the tool `dbc`, and has none of its code.

## semaform-dialect

| Files | Origin | Version | Licence | Decision |
|---|---|---|---|---|
| `docs/snowflake.md` | Written by hand. It quotes single sentences from Snowflake's documentation, with the address of each page: 89 quotes, the longest of 22 words | Read on 29 December 2026 | Ours, apart from the quotes, which are Snowflake's | Include, see the open question |
| `docs/databricks.md` | The same from the documentation of Databricks: 109 quotes, the longest of 22 words. A few are lines from the source of Apache Spark | Read on 29 December 2026. Spark 3.5.2 and 4.1.1 | Ours, apart from the quotes, which are those of Databricks, and of Apache Spark, Apache-2.0 | Include, see the open question |
| `tests/cases/*.tsv`, `tests/cases/rows/*.tsv`, `tests/cases/model.yaml` | Written for our tests. The expected SQL and results are worked out by hand from the rules in both files above and from Ossie's `core-spec/expression_language.md` | Ossie at `f04ba81` | Ours. Names of functions from Ossie, Apache-2.0 | Include |

## Dependencies

Packages do not contain their dependencies. A program that uses them does, and has to follow their
licences. These are accepted for what a program needs to build and to run:

| Licence | For example | What follows |
|---|---|---|
| Apache-2.0, also as a choice | Arrow, the ADBC crates, most others | Include licence and notices |
| MIT | `bytes`, `tokio`, `winnow` | Include the licence |
| Unicode-3.0 | `icu_casemap_data` and `icu_properties_data`, which have tables made from Unicode's data, and the crates around them | Include the licence |
| ISC | `libloading` | Include the licence |
| Zlib | `foldhash` | Nothing for programs |
| CC0-1.0 | `tiny-keccak` | Nothing |

A dependency under any other licence fails the check until somebody has looked at it and added it
here and in `release/deny.toml`.

## Open questions

- The owner has not yet decided whether the quotes in the two documents of `semaform-dialect` can be published. They are short and
  name their source. If not, each becomes a sentence of our own before the first release.
