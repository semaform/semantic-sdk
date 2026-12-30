# Release VERSION

## Approval

| | |
|---|---|
| Commit | |
| Evidence | Where the folder is kept, and the SHA-256 checksum of its `report.md` |
| Did not run | Each line of the report with `NOT RUN`, and why that is acceptable |
| Exceptions | |
| Approved by, on | |

The owner agrees to release the packages with these checksums under the Apache License 2.0:

```text
the lines of SHA256SUMS
```

`cargo publish` makes each archive once more. That it is the same as the approved one is checked with a dry run
before, and is certain only afterwards. This is accepted.

## Publication

State: `not published`, `incomplete` or `complete`

The state of a crate is `public`, `different` (public, but not what was approved), `withdrawn` or `absent`. The last column says `approved` if it is the
checksum above.

| Crate | State | Since | Checksum on crates.io |
|---|---|---|---|
| semaform-model | absent | | |
| semaform-expr | absent | | |
| semaform-dialect | absent | | |
| semaform-adbc | absent | | |

Replaced by:
