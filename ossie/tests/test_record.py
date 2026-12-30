"""Tests of record.py and of `compare.sh --record`."""

import make
import record as records
from clone import Clone, Repository, Stop
from inputs import Input, collect
from record import Line, Record


class Records(make.Case):
    def example(self, **changes) -> Record:
        key = ("document", "yaml", "a" * 64)
        lines = [
            Line(
                key,
                (("base", 'a\t"b"/é.yaml'), ("ours", "c.yaml")),
                "accepted",
                "refused",
                "accepted",
                (("OSS020", "warning", 2),),
            ),
            Line(("expression", "sql", "b" * 64), (("commit", "x.txt"),), "refused", "not judged", "refused", ()),
        ]
        return Record(
            **{
                "base": "1" * 40,
                "commit": "2" * 40,
                "sdk_commit": "3" * 40,
                "tools": {"python": "3.11.5", "pyyaml": "6.0.5"},
                "lines": lines,
            }
            | changes
        )

    def assert_stops(self, text, function, *arguments):
        with self.assertRaises(Stop) as caught:
            function(*arguments)
        self.assertIn(text, str(caught.exception))

    def test_round_trip(self):
        record = self.example()
        content = records.write(record)
        self.assertEqual(records.read(content), record)
        self.assertEqual(records.write(records.read(content)), content)
        self.assertEqual(content.count(b"\n"), 6 + 1 + 2)

    def test_what_is_not_a_record(self):
        lines = records.write(self.example()).decode().split("\n")
        columns, first, second = lines[6:9]

        def with_line(number, line):
            return "\n".join([*lines[:number], *([] if line is None else [line]), *lines[number + 1 :]])

        for content, text in [
            (with_line(6, columns + "\tmore"), "columns"),
            (with_line(6, columns.replace("\tpaths", "")), "columns"),
            (with_line(6, None), "columns"),
            ("", "columns"),
            (with_line(0, None), "`ossie base`"),
            (with_line(0, lines[0] + "0"), "`ossie base`"),
            (with_line(8, None), "2 inputs"),
            (with_line(3, "# inputs: 3"), "3 inputs"),
            (with_line(3, None), "how many inputs"),
            (with_line(8, first), "line 9"),
            (with_line(7, f"{second}\n{first}"), "line 9"),
            (with_line(8, second + "\tmore"), "line 9"),
            (with_line(8, second.replace("refused", "maybe", 1)), "line 9"),
            (with_line(8, second.replace("b" * 64, "b" * 63)), "line 9"),
            (with_line(8, second.replace("commit", "other")), "line 9"),
            (with_line(8, second.replace("[[", "[")), "line 9"),
            ("\n".join(lines).rstrip("\n"), "end"),
            *[
                (with_line(7, first.replace('["OSS020","warning",2]', it)), "line 8")
                for it in ['["OSS020","warning",1.9]', '["OSS020","warning",true]', '["OSS020","warning",0]']
                + ['["OSS020","other",2]', '[1,"warning",2]', '["OSS020","warning"]']
            ],
        ]:
            with self.subTest(content[-120:]):
                self.assert_stops(text, records.read, content.encode())
        self.assert_stops("UTF-8", records.read, b"\xff")

    def repositories(self):
        path, (base, commit) = make.ossie(
            self.folder / "ossie", [make.BASE_FILES, {"examples/minimal.yaml": make.MODEL + "# new\n"}]
        )
        sdk = make.sdk(self.folder / "sdk", base)
        return Clone(path), base, commit, sdk

    def line(self, kind, format, content, *paths):
        it = Input(kind, format, content.encode())
        return Line(it.key, paths, "accepted", "accepted", "accepted", ())

    def test_contents_come_from_git(self):
        clone, base, commit, sdk = self.repositories()
        at = make.git(sdk, "rev-parse", "HEAD")
        deleted, edited = f"{make.CASES}/one.yaml", f"{make.NAMES}/two.yaml"
        edge_cases = f"{make.TOOLS}/edge_cases.txt"
        make.commit(sdk, {deleted: None, edited: "other\n", edge_cases: "x\n"})
        lines = [
            self.line("document", "yaml", make.MODEL, ("base", "examples/minimal.yaml")),
            self.line("document", "yaml", make.MODEL + "# new\n", ("commit", "examples/minimal.yaml")),
            self.line("document", "yaml", make.MODEL + "# one\n", ("ours", deleted)),
            self.line("document", "yaml", make.MODEL + "# two\n", ("ours", edited)),
            self.line("expression", "sql", "a - b", ("ours", edge_cases)),
            self.line("expression", "sql", "SUM(", ("base", make.INVALID), ("commit", make.INVALID)),
        ]
        record = self.example(base=base, commit=commit, sdk_commit=at, lines=lines)
        found = records.contents(record, clone, Repository(sdk))
        self.assertEqual([it.key for it in found], [it.key for it in lines])
        self.assertEqual([tuple(it.paths) for it in found], [it.paths for it in lines])
        self.assertEqual(found[2].content, (make.MODEL + "# one\n").encode())
        self.assertEqual(found[4].content, b"a - b")

        minimal = ("base", "examples/minimal.yaml")
        for wrong, text in [
            (self.line("document", "yaml", "other", minimal), "examples/minimal.yaml"),
            (self.line("document", "yaml", make.MODEL, minimal, ("commit", minimal[1])), minimal[1]),
            (self.line("document", "yaml", make.MODEL, ("base", "gone.yaml")), "gone.yaml"),
            (self.line("expression", "sql", "c", ("ours", edge_cases)), "edge_cases.txt"),
            (self.line("expression", "sql", "c", ("ours", "gone.txt")), "gone.txt"),
        ]:
            with self.subTest(text):
                record = self.example(base=base, commit=commit, sdk_commit=at, lines=[wrong])
                self.assert_stops(text, records.contents, record, clone, Repository(sdk))

    def compare(self, sdk, clone, commit, file, **options):
        return self.run_script(sdk / "ossie/compare.sh", clone.path, commit, "--record", file, **options)

    def test_two_runs_with_a_record(self):
        path, (base, commit) = make.ossie(
            self.folder / "ossie",
            [make.BASE_FILES, {"validation/validate.py": make.validator(("NOT-ANY-MORE",))}],
        )
        clone, sdk = Clone(path), make.sdk(self.folder / "sdk", base)
        edge_cases = f"{make.TOOLS}/edge_cases.txt"
        make.commit(
            sdk,
            {
                f"{make.CASES}/warns.yaml": make.MODEL + "# WARNS-W1\n",
                edge_cases: "NOT-ANY-MORE\nNOT-FOR-US\n",
                make.JUDGE: make.judge(("NOT-FOR-US",)),
            },
        )
        found = []
        for name in ["a.tsv", "b.tsv"]:
            done = self.compare(sdk, clone, commit, name, cwd=self.folder)
            self.assertEqual((done.returncode, done.stderr), (0, ""))
            self.assertIn("# What changed in Ossie", done.stdout)
            found.append((self.folder / name).read_bytes())
        self.assertEqual(found[0], found[1])
        record = records.read(found[0])
        head = make.git(sdk, "rev-parse", "HEAD")
        self.assertEqual((record.base, record.commit, record.sdk_commit), (base, commit, head))
        self.assertEqual(record.tools["sqlglot"], "30.41.0")
        # A warning of an accepted input is kept.
        warned = [it for it in record.lines if it.diagnostics == (("W1", "warning", 1),)]
        self.assertEqual([it.ours for it in warned], ["accepted"])
        inputs, _ = collect(clone, base, commit, Repository(sdk), head)
        self.assertEqual([it.key for it in record.lines], [it.key for it in inputs])
        self.assertEqual(records.contents(record, clone, Repository(sdk)), inputs)
        verdicts = {it.key: (it.base, it.commit, it.ours) for it in record.lines}
        for text, expected in [
            (b"NOT-ANY-MORE", ("accepted", "refused", "accepted")),
            (b"NOT-FOR-US", ("accepted", "accepted", "refused")),
        ]:
            self.assertEqual(verdicts[Input("expression", "sql", text).key], expected)
        # Nothing else is left behind.
        self.assertEqual({it.name for it in self.folder.iterdir()}, {"ossie", "sdk", "cargo", "a.tsv", "b.tsv"})
        self.assertNotIn(str(self.folder).encode(), found[0])

    def test_a_checkout_without_some_files(self):
        path, (base, commit) = make.ossie(
            self.folder / "ossie",
            [make.BASE_FILES | {"validation/validate.py": make.validator(("KNOWN",))}, {"README.md": "2\n"}],
        )
        sdk, name = make.sdk(self.folder / "sdk", base), f"{make.NAMES}/name.yaml"
        make.commit(sdk, {name: "#! differs: it is known\n" + make.MODEL + "# KNOWN\n"})
        make.git(sdk, "update-index", "--skip-worktree", name)
        (sdk / name).unlink()
        done = self.compare(sdk, Clone(path), commit, self.folder / "a.tsv")
        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertIn("`it is known`", done.stdout)

    def test_a_clean_tree_is_needed(self):
        clone, _, commit, sdk = self.repositories()
        # Not reached, as nothing is judged.
        make.commit(sdk, {make.JUDGE: "nonsense"})
        for name, content in [("README.md", "x\n"), (make.JUDGE, "other")]:
            with self.subTest(name):
                make.write(sdk, {name: content})
                done = self.compare(sdk, clone, commit, self.folder / "a.tsv")
                self.assertEqual((done.returncode, done.stdout), (2, ""))
                self.assertIn("has changes", done.stderr)
                make.git(sdk, "stash", "-q", "-u")
        self.assertFalse((self.folder / "a.tsv").exists())

    def test_write_new(self):
        file = self.folder / "a.tsv"
        records.write_new(file, b"a\n")
        self.assert_stops("is there already", records.write_new, file, b"b\n")
        self.assertEqual(file.read_bytes(), b"a\n")
        self.assert_stops("cannot write", records.write_new, self.folder / "no/a.tsv", b"")
        self.assertEqual([it.name for it in self.folder.iterdir()], ["a.tsv"])

    def test_nothing_is_overwritten(self):
        clone, _, commit, sdk = self.repositories()
        make.commit(sdk, {make.JUDGE: "nonsense"})
        file = self.folder / "a.tsv"
        file.write_text("mine\n")
        done = self.compare(sdk, clone, commit, file)
        self.assertEqual((done.returncode, done.stdout), (2, ""))
        self.assertIn("is there already", done.stderr)
        self.assertEqual(file.read_text(), "mine\n")
        done = self.compare(sdk, clone, commit, self.folder / "no/a.tsv")
        self.assertEqual((done.returncode, done.stdout), (2, ""))
        self.assertIn("no folder", done.stderr)
