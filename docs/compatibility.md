# What a version promises

This is for the time before 1.0.

All crates of a release have the same version, also those that did not change. They need each other in
that version or a later one with the same second number.

| Change | Example |
|---|---|
| The second number is raised | A change that can break a caller. Also a higher lowest Rust version |
| The third number is raised | Anything else |

## What a caller can rely on

- the public Rust items
- the codes of errors and diagnostics, and what they mean
- the major versions of Arrow in the interface of `semaform-adbc`
- the versions of the Apache Ossie format that are read

A caller cannot rely on the texts of messages.

A new warning, one that is gone, or an error for a document that was accepted by mistake, is not a break. The
change log names it. Another code for the same problem is a break.

## Apache Ossie

Its version is independent of ours. The change log says for each release which one is supported. At present
it is `0.3.0.dev0`, as of commit `f04ba81e3ba6ada74d7f19208af8709bedb10252`. That is a version under development, and later
ones can differ under the same number. [The supported version of Apache Ossie](ossie.md) says when that commit
changes, how, and which of our numbers is then raised.

## How it is checked

`release/evidence.sh` compares each crate with its last public version by `cargo-semver-checks`. That
finds many breaks in Rust items, but not all, and none in codes or behavior. Those are for the reviewer
of a change.
