#!/usr/bin/env python3
"""Records reference behavior that the Rust tests compare against.

    record_upstream.py scalars > tests/fixtures/yaml11_scalars.tsv

Needs PyYAML. CI does not run this; it uses the recorded files.
"""

import platform
import sys

import yaml

SCALARS = """
010 0o17 0b11 1_000 1:30 1e3 0x1F -0 -0.0 1e400 .inf .nan
y n yes NO on Off TRUE false null ~ Null = << 1.5e3 1.0e+3 1.0e+400 .5 +.5 5.
-0x1F 0b_ 0x_ 0888 007 08 12e03 1:30.5 -.INF .NaN +.nan +1 10 1.5 5e 1__0 1:60
2024-01-01 2024-1-1 2024-02-30 2024-01-01T00:00:00Z 24:00:00 orders x-y 0.1.1
0.3.0.dev0 -1_0:2 0x1f_ +0b01 1.e+3 nUll yEs - -- .
""".split() + ["2024-1-1 1:02:03 +01:00", ""]


def scalars() -> None:
    print(f"# Python {platform.python_version()}, PyYAML {yaml.__version__}")
    loader = yaml.SafeLoader("")
    for text in SCALARS:
        tag = loader.resolve(yaml.ScalarNode, text, (True, False))
        print(f"{text}\t{tag.rsplit(':', 1)[1]}")


if __name__ == "__main__":
    if sys.argv[1:] != ["scalars"]:
        sys.exit(__doc__)
    scalars()
