"""Tests of inputs.py."""

import make
from clone import Clone, Repository, Stop
from inputs import collect


class Inputs(make.Case):
    def collect(self, first=None, second=None, ours=None, at=None):
        """The inputs by their names, and what was left out."""
        path, (base, commit) = make.ossie(
            self.folder / "ossie", [make.BASE_FILES | (first or {}), second or {}]
        )
        sdk = make.sdk(self.folder / "sdk", base)
        make.write(sdk, ours or {})
        inputs, left_out = collect(Clone(path), base, commit, Repository(sdk), "HEAD" if at else None)
        self.assertEqual([it.key for it in inputs], sorted({it.key for it in inputs}))
        return inputs, left_out

    def paths(self, inputs, format=None):
        return [it.paths for it in inputs if format in (None, it.format)]

    def test_all_places(self):
        inputs, left_out = self.collect()
        found = sorted(path for it in inputs for path in it.paths)
        self.assertEqual(
            found,
            sorted(
                [
                    (origin, path)
                    for origin in ("base", "commit")
                    for path in [
                        "examples/minimal.yaml",
                        "compliance/query/shop.ossie.yaml",
                        "compliance/expressions/valid.txt",
                        "compliance/expressions/invalid.txt",
                    ]
                ]
                + [
                    ("ours", f"{make.CASES}/one.yaml"),
                    ("ours", f"{make.NAMES}/two.yaml"),
                    ("ours", f"{make.TOOLS}/edge_cases.txt"),
                    ("ours", f"{make.TOOLS}/examples.txt"),
                ]
            ),
        )
        self.assertEqual(left_out, [])
        texts = {it.content for it in inputs if it.kind == "expression"}
        self.assertEqual(texts, {b"SUM(a)", b"SUM(", b"a - b", b"order_id"})

    def test_same_bytes_as_json_and_yaml_are_two(self):
        text = '{"datasets": []}'
        inputs, _ = self.collect({"examples/a.json": text, "examples/a.yaml": text, "examples/a.YML": text})
        same = [it for it in inputs if it.content == text.encode()]
        self.assertEqual([it.format for it in same], ["json", "yaml"])
        self.assertEqual(same[0].hash, same[1].hash)
        self.assertEqual(
            same[1].paths,
            [(at, f"examples/a.{end}") for at in ("base", "commit") for end in ("YML", "yaml")],
        )

    def test_one_input_has_all_its_paths(self):
        inputs, _ = self.collect(ours={f"{make.CASES}/same.yaml": make.MODEL})
        self.assertIn(
            [
                ("base", "examples/minimal.yaml"),
                ("commit", "examples/minimal.yaml"),
                ("ours", f"{make.CASES}/same.yaml"),
            ],
            self.paths(inputs),
        )

    def test_a_changed_file_is_two_inputs(self):
        inputs, _ = self.collect(second={"examples/minimal.yaml": make.MODEL + "# new\n"})
        same = {it.paths[0][0]: it for it in inputs if it.paths[0][1] == "examples/minimal.yaml"}
        self.assertEqual(set(same), {"base", "commit"})
        self.assertTrue(same["base"].is_at_base)
        self.assertFalse(same["commit"].is_at_base)
        self.assertTrue(all(it.is_at_base for it in inputs if it.paths[0][0] == "ours"))

    def test_only_models(self):
        inputs, left_out = self.collect(
            first={"examples/other.yaml": "concepts: []\n"},
            second={
                "examples/list.json": "[1]",
                "examples/broken.yaml": "a: [\n",
                "examples/broken.json": "{",
                "examples/tag.yaml": "datasets: !!python/name:os.system []\n",
                "examples/readme.md": "datasets: []\n",
            },
            ours={f"{make.CASES}/broken.yaml": "a: [\n"},
        )
        self.assertEqual(
            left_out,
            [
                ("examples/broken.json", "cannot be read as JSON", "commit"),
                ("examples/broken.yaml", "cannot be read as YAML", "commit"),
                ("examples/list.json", "has no `datasets`", "commit"),
                ("examples/other.yaml", "has no `datasets`", "base and commit"),
                ("examples/readme.md", "is neither YAML nor JSON", "commit"),
            ],
        )
        self.assertIn([("commit", "examples/tag.yaml")], self.paths(inputs))
        self.assertIn([("ours", f"{make.CASES}/broken.yaml")], self.paths(inputs))

    def test_models_that_only_some_readers_take(self):
        """Whether they are good is for the judges to say."""
        for name, content in {
            "a.json": '\ufeff{"datasets": []}',
            "b.json": '{"datasets": [' + "1" * 5000 + "]}",
            "c.yaml": "\ufeffdatasets: []\n",
        }.items():
            with self.subTest(name):
                self.setUp()
                inputs, left_out = self.collect(second={f"examples/{name}": content})
                self.assertEqual(left_out, [])
                self.assertIn(content.encode(), [it.content for it in inputs])

    def test_expression_lists(self):
        inputs, _ = self.collect(
            {"compliance/expressions/valid.txt": "\n  \n# no\nx -- #1\nx -- #1\r\n #a\na\u2028b\n"},
            ours={f"{make.TOOLS}/examples.txt": "x -- #1\n"},
        )
        texts = {it.content.decode(): it for it in inputs if it.kind == "expression"}
        self.assertEqual(set(texts), {"x -- #1", " #a", "a\u2028b", "SUM(", "a - b"})
        self.assertEqual(len(texts["x -- #1"].paths), 3)
        self.assertEqual(texts["a - b"].format, "sql")

    def test_our_own_from_a_commit_or_as_they_are(self):
        name = f"{make.CASES}/new.yaml"
        for at in (True, False):
            with self.subTest(at):
                self.setUp()
                inputs, _ = self.collect(ours={name: "new: 1\n"}, at=at)
                self.assertEqual([("ours", name)] in self.paths(inputs), not at)

    def test_a_missing_list_stops(self):
        for name in make.LISTS:
            for position, content in [(0, None), (1, None), (1, "# nothing\n")]:
                with self.subTest(name, position=position, content=content):
                    self.setUp()
                    commits = [dict(make.BASE_FILES), {}]
                    if position == 0:
                        del commits[0][name]
                    else:
                        commits[1] = {name: content}
                    path, (base, commit) = make.ossie(self.folder / "ossie", commits)
                    sdk = Repository(make.sdk(self.folder / "sdk", base))
                    with self.assertRaises(Stop) as caught:
                        collect(Clone(path), base, commit, sdk, None)
                    self.assertIn(name, str(caught.exception))
                    self.assertIn([base, commit][position], str(caught.exception))

    def test_a_folder_without_models_stops(self):
        for name, path_of_model in [
            ("examples", "examples/minimal.yaml"),
            ("compliance", "compliance/query/shop.ossie.yaml"),
        ]:
            with self.subTest(name):
                self.setUp()
                with self.assertRaises(Stop) as caught:
                    self.collect(second={path_of_model: None, "other/a.yaml": make.MODEL})
                self.assertIn(f"`{name}` has no model", str(caught.exception))

    def test_ours_have_to_be_there(self):
        with self.assertRaises(Stop) as caught:
            self.collect(ours={f"{make.TOOLS}/edge_cases.txt": None})
        self.assertIn("edge_cases.txt", str(caught.exception))
