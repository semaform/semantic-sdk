"""Reads which commit of Ossie our crates support."""

import re

from clone import Repository, Stop

LIBRARY = "crates/semaform-model/src/lib.rs"


def pin(sdk: Repository, at: str | None) -> str:
    text = (sdk.read(at, LIBRARY) or b"").decode()
    found = re.findall(r'^pub const SPEC_COMMIT: &str = "([0-9a-f]{40})";$', text, re.MULTILINE)
    if len(found) != 1:
        raise Stop(f"{LIBRARY} does not say which commit of Ossie is supported")
    return found[0]
