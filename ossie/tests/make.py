"""Makes the small repositories that the tests use."""

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
APACHE = "https://github.com/apache/ossie"
# The same for every repository, so that commits have the same hash each time.
ENVIRONMENT = {
    "PATH": os.environ["PATH"],
    "HOME": os.environ.get("HOME", "/"),
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "A",
    "GIT_AUTHOR_EMAIL": "a@example.com",
    "GIT_AUTHOR_DATE": "2026-01-02T03:04:05Z",
    "GIT_COMMITTER_NAME": "A",
    "GIT_COMMITTER_EMAIL": "a@example.com",
    "GIT_COMMITTER_DATE": "2026-01-02T03:04:05Z",
}


def git(folder: Path, *arguments: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(folder), *arguments], env=ENVIRONMENT, capture_output=True, text=True
    )
    if done.returncode:
        raise AssertionError(f"git {arguments}: {done.stderr}")
    return done.stdout.strip()


def write(folder: Path, files: dict[str, bytes | str | None]) -> None:
    """Writes the files, and removes those that are None."""
    for name, content in files.items():
        path = folder / name
        if content is None:
            path.unlink()
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content.encode() if isinstance(content, str) else content)


def commit(folder: Path, files: dict[str, bytes | str | None], title: str = "A change") -> str:
    write(folder, files)
    git(folder, "add", "-A", "-f")
    git(folder, "commit", "-q", "--allow-empty", "-m", title)
    return git(folder, "rev-parse", "HEAD")


def pin(folder: Path) -> str:
    """The commit that the crates in this folder support."""
    text = (folder / "crates/semaform-model/src/lib.rs").read_text()
    return re.search(r'^pub const SPEC_COMMIT: &str = "([0-9a-f]{40})";$', text, re.MULTILINE)[1]


def ossie(
    folder: Path, commits: list[dict[str, bytes | str | None]], titles: list[str] | None = None
) -> tuple[Path, list[str]]:
    """A repository with these commits, which says that it was cloned from Apache."""
    folder.mkdir(parents=True)
    git(folder, "init", "-q", "-b", "main")
    titles = titles or [f"Change {number}" for number in range(len(commits))]
    hashes = [commit(folder, files, title) for files, title in zip(commits, titles, strict=True)]
    git(folder, "remote", "add", "origin", APACHE)
    git(folder, "update-ref", "refs/remotes/origin/main", hashes[-1])
    return folder, hashes


def copy(folder: Path) -> Path:
    """A repository with the files of this one, as they are now."""
    names = git(ROOT, "ls-files", "-co", "--exclude-standard").splitlines()
    for name in names:
        if (ROOT / name).is_file():
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, folder / name)
    git(folder, "init", "-q", "-b", "main")
    commit(folder, {})
    return folder


class Case(unittest.TestCase):
    """A test with a folder of its own."""

    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name).resolve()

    def run_script(self, script: Path, *arguments: object, **options) -> subprocess.CompletedProcess:
        # Not in the checkout, where `commit` would add it.
        environment = os.environ | {"CARGO_TARGET_DIR": str(self.folder / "cargo")}
        return subprocess.run(
            ["sh", str(script), *map(str, arguments)],
            capture_output=True,
            text=True,
            **{"env": environment} | options,
        )


MODEL = """version: "0.3.0.dev0"
name: shop
datasets:
  - name: orders
    source: a.b.orders
"""
VALID, INVALID = "compliance/expressions/valid.txt", "compliance/expressions/invalid.txt"
LISTS = {VALID: "# Sums\nSUM(a)\n", INVALID: "SUM(\n"}
# What every revision of Ossie has to have.
BASE_FILES = {
    "README.md": "Ossie\n",
    "core-spec/ossie-schema.json": '{"properties": {"version": {"const": "0.3.0.dev0"}}}\n',
    "core-spec/grammar/OssieExpression.g4": "grammar OssieExpression;\n",
    "core-spec/expression_language.md": "Expressions\n",
    "core-spec/relational_semantics.md": "Relations\n",
    "core-spec/wide_table_semantics.md": "Wide tables\n",
    "core-spec/spec.md": "Models\n",
    "examples/minimal.yaml": MODEL,
    "compliance/query/shop.ossie.yaml": MODEL + "# compliance\n",
    **LISTS,
}
CASES = "crates/semaform-model/tests/cases"
NAMES = "crates/semaform-expr/tests/names"
TOOLS = "crates/semaform-expr/tests/tools"


def sdk(folder: Path, commit_of_ossie: str) -> Path:
    """A small repository with what the scripts read from ours."""
    folder.mkdir(parents=True)
    git(folder, "init", "-q", "-b", "main")
    commit(
        folder,
        SDK_FILES
        | {
            ".gitignore": "target/\n",
            "crates/semaform-model/src/lib.rs": f'pub const SPEC_COMMIT: &str = "{commit_of_ossie}";\n',
            f"{CASES}/one.yaml": MODEL + "# one\n",
            f"{CASES}/one.expect.json": '{"reason": null}\n',
            f"{CASES}/upstream.json": "{}\n",
            f"{NAMES}/two.yaml": MODEL + "# two\n",
            f"{NAMES}/upstream.json": "{}\n",
            f"{TOOLS}/edge_cases.txt": "# ours\na - b\n",
            f"{TOOLS}/examples.txt": "order_id\n",
            "crates/semaform-expr/tests/reference.tsv": f"# ossie: {commit_of_ossie}\nBAD\tKNOWN x\t\nBAD\tKNOWN '\\\\'\t\nOK\ta - b\t(- a b)\n",
            **{
                str(path.relative_to(ROOT)): path.read_bytes()
                for pattern in ["py/*.py", "*.sh", "requirements.txt"]
                for path in (ROOT / "ossie").glob(pattern)
            },
        },
    )
    git(folder, "update-ref", "refs/remotes/origin/main", "HEAD")
    return folder


def validator(refused: tuple[str, ...] = (), more: str = "", needs: str = "") -> str:
    """A validator that prints and answers as Ossie's does. `refused` are words."""
    return f'''# /// script
# requires-python = ">=3.11"
# dependencies = [
#     "pyyaml>=6.0.3",{needs}
# ]
# ///
import json
import os
import sys
from pathlib import Path

SQLGLOT_AVAILABLE, SQLGLOT_TOO_OLD = True, False


class ValidationWarning(str):
    pass


def problem(text):
    if "CRASHES" in text:
        raise KeyError("CRASHES")
    if "ENDS" in text:
        os._exit(9)
    if "ENVIRONMENT" in text:
        return "home " + os.environ["HOME"] + " and " + " ".join(sorted(os.environ))
    return next((f"has {{word}}" for word in {tuple(refused)!r} if word in text), None)


def validate_sql_expression(expr, dialect, context):
    print("noise")
    if "WARNS" in expr:
        return ValidationWarning("[SQL] a warning")
    found = "unbalanced" if expr.count("(") != expr.count(")") else problem(expr)
    return f"[SQL] {{context}}: {{found}}" if found else None


def main():
    path = Path(sys.argv[1])
    text = path.read_text()
    schema = json.loads((Path(__file__).parents[1] / "core-spec/ossie-schema.json").read_text())
    if "UNREADABLE" in text:
        print("Error: Invalid YAML: while parsing", path)
        sys.exit(1)
    if "MISSING" in text:
        print("Missing dependencies. Install with:")
        sys.exit(1)
    if "SILENT" in text:
        sys.exit(0)
    if "WARNS" in text:
        print("  [SQL] Warning: Validation FAILED with 1 error(s):")
    try:
        found = problem(text)
    except KeyError as error:
        print(f"Error: KeyError while validating {{path}}: {{error}}")
        sys.exit(1)
    if schema["properties"]["version"]["const"] not in text or '"datasets": "' in text:
        found = "[Schema] not as the schema says"
    if found:
        print("\\nValidation FAILED with 1 error(s):\\n")
        print("  " + found)
        sys.exit(1)
    print("Validation PASSED:", path.name)

{more}

if __name__ == "__main__":
    main()
'''


BASE_FILES["validation/validate.py"] = validator()


def judge(refused: tuple[str, ...] = ()) -> str:
    """A program without dependencies that answers as `ossie-judge` does."""
    words = ", ".join(f'"{word}"' for word in refused)
    return (
        "const REFUSED: &[&str] = &[" + words + "];"
        + r"""
use std::io::{BufRead, Write};

fn after<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let start = line.find(name)? + name.len();
    Some(&line[start..start + line[start..].find('"')?])
}

fn main() {
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let id = after(&line, "\"id\": \"").unwrap();
        let text = match after(&line, "\"path\": \"") {
            Some(path) => std::fs::read_to_string(path).unwrap(),
            None => line.clone(),
        };
        let mut found = Vec::new();
        for code in ["W1", "W2"] {
            if text.contains(&format!("WARNS-{code}")) {
                found.push(format!("[\"{code}\", \"warning\", 1]"));
            }
        }
        if text.contains("OURS-ENDS") {
            std::process::exit(3);
        }
        let mut verdict = "accepted";
        let is_unbalanced = text.matches('(').count() != text.matches(')').count();
        if is_unbalanced || text.contains("\"datasets\": \"") || REFUSED.iter().any(|it| text.contains(it)) {
            verdict = "refused";
            let code = if text.contains("OTHER-CODE") { "E2" } else { "E1" };
            found.insert(0, format!("[\"{code}\", \"error\", 1]"));
        }
        if text.contains("OURS-UNKNOWN") {
            verdict = "not judged";
            found.clear();
        }
        let message = if verdict == "accepted" { "" } else { "ours says so" };
        println!(
            "{{\"id\": \"{id}\", \"verdict\": \"{verdict}\", \"diagnostics\": [{}], \"message\": \"{message}\"}}",
            found.join(", ")
        );
        std::io::stdout().flush().unwrap();
    }
}
"""
    )


JUDGE = "ossie/judge/src/main.rs"
SDK_FILES = {
    "Cargo.toml": '[workspace]\nresolver = "3"\nmembers = ["ossie/judge"]\n',
    "Cargo.lock": 'version = 4\n\n[[package]]\nname = "ossie-judge"\nversion = "0.1.0"\n',
    "ossie/judge/Cargo.toml": '[package]\nname = "ossie-judge"\nversion = "0.1.0"\nedition = "2024"\n',
    JUDGE: judge(),
}
