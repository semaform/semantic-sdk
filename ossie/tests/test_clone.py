"""Tests of clone.py."""

import os
from unittest import mock

import make
from clone import Clone, Repository, Stop


class Clones(make.Case):
    def two(self, **changes) -> tuple[Clone, str, str]:
        path, (base, commit) = make.ossie(self.folder / "ossie", [make.BASE_FILES, changes])
        return Clone(path), base, commit

    def test_the_clone_stays_as_it_is(self):
        clone, base, commit = self.two(**{"new.md": "new\n"})
        path = clone.path
        make.git(path, "switch", "-q", "-c", "mine", base)
        make.write(path, {"examples/minimal.yaml": "changed: 1\n", "staged.txt": "a\n"})
        make.git(path, "add", "staged.txt")
        make.write(path, {"untracked.txt": "b\n"})

        def state():
            files = {it: it.stat().st_mtime_ns for it in path.rglob("*") if it.is_file()}
            status = make.git(path, "--no-optional-locks", "status", "--porcelain=v2", "--branch")
            return files, status, make.git(path, "show-ref")

        before = state()
        clone.check(base, clone.resolve("origin/main"))
        self.assertEqual(clone.read(base, "examples/minimal.yaml"), make.MODEL.encode())
        clone.extract(commit, self.folder / "out")
        clone.diff(base, commit, "new.md")
        clone.commits(base, commit)
        self.assertEqual(state(), before)
        out = self.folder / "out"
        self.assertEqual((out / "examples/minimal.yaml").read_text(), make.MODEL)
        self.assertEqual((out / "new.md").read_text(), "new\n")
        self.assertFalse((out / "staged.txt").exists())

    def assert_stops(self, text, function, *arguments):
        with self.assertRaises(Stop) as caught:
            function(*arguments)
        self.assertIn(text, str(caught.exception))

    def test_stops(self):
        clone, base, commit = self.two()
        make.git(clone.path, "switch", "-q", "-c", "fork")
        fork = make.commit(clone.path, {"fork.md": "x\n"})
        self.assert_stops("is not in the branch `main`", clone.check, base, fork)
        self.assert_stops("does not come after", clone.check, commit, base)
        self.assert_stops("there is no commit `nothing`", clone.resolve, "nothing")
        self.assert_stops("there is no commit", clone.resolve, "--all")
        make.git(clone.path, "remote", "remove", "origin")
        self.assert_stops("no remote", clone.check, base, commit)
        self.assert_stops("is not a Git repository", Clone, self.folder)

    def test_a_clone_that_was_never_fetched(self):
        clone, base, commit = self.two()
        make.git(clone.path, "update-ref", "-d", "refs/remotes/origin/main")
        self.assert_stops("has no branch `main`", clone.check, base, commit)

    def test_addresses(self):
        clone, base, commit = self.two()
        for address, is_apache in [
            ("https://github.com/apache/ossie", True),
            ("https://github.com/apache/ossie.git", True),
            ("git@github.com:apache/ossie.git", True),
            ("https://github.com/apache/ossie-x", False),
            ("https://example.com/apache/ossie", False),
            ("https://github.com/somebody/ossie", False),
        ]:
            with self.subTest(address):
                make.git(clone.path, "remote", "set-url", "origin", address)
                if is_apache:
                    clone.check(base, commit)
                else:
                    self.assert_stops("no remote", clone.check, base, commit)

    def test_the_remote_can_have_another_name(self):
        clone, base, commit = self.two()
        make.git(clone.path, "remote", "add", "mine", "https://github.com/somebody/ossie")
        make.git(clone.path, "update-ref", "refs/remotes/mine/main", base)
        make.git(clone.path, "remote", "rename", "origin", "apache")
        clone.check(base, commit)

    def test_a_clone_without_files(self):
        full, base, commit = self.two(**{"new.md": "new\n"})
        make.git(full.path, "config", "uploadpack.allowFilter", "true")
        for name, option in [("partial", "--filter=blob:none"), ("shallow", "--depth=1")]:
            with self.subTest(name):
                path = self.folder / name
                make.git(self.folder, "clone", "-q", "--bare", option, full.path.as_uri(), str(path))
                make.git(path, "remote", "set-url", "origin", make.APACHE)
                make.git(path, "update-ref", "refs/remotes/origin/main", commit)
                before = sorted(path.glob("objects/**/*"))
                self.assert_stops("full clone", Clone(path).check, base, commit)
                self.assertEqual(sorted(path.glob("objects/**/*")), before)

    def test_changes(self):
        path, hashes = make.ossie(
            self.folder / "ossie",
            [make.BASE_FILES, {"a é.md": "1\n2\n"}, {"b.md": "x\n"}, {"a é.md": "2\n3\n4\n"}],
            ["First", "Second", "Third", "Fourth"],
        )
        clone = Clone(path)
        self.assertEqual(
            clone.commits(hashes[0], hashes[3]),
            [(it, "2026-01-02", title) for it, title in zip(hashes[1:], ["Second", "Third", "Fourth"])],
        )
        self.assertEqual([it[2] for it in clone.commits(hashes[0], hashes[3], "a é.md")], ["Second", "Fourth"])
        self.assertEqual(clone.counts(hashes[1], hashes[3], "a é.md"), (2, 1))
        self.assertEqual(clone.counts(hashes[1], hashes[3], "README.md"), (0, 0))
        self.assertIn("+3\n+4\n", clone.diff(hashes[1], hashes[3], "a é.md"))
        self.assertIsNone(clone.read(hashes[0], "a é.md"))
        self.assertIn("a é.md", clone.files(hashes[1]))
        self.assertEqual(
            clone.top(hashes[0]), ["README.md", "compliance", "core-spec", "examples", "validation"]
        )

    def test_names_that_move(self):
        clone, base, commit = self.two(**{"README.md": "Ossie 2\n"})
        make.git(clone.path, "branch", "same", base)
        self.assert_stops("does not come after", clone.check, base, "same")
        self.assertEqual(clone.read("main", "README.md"), b"Ossie 2\n")
        make.commit(clone.path, {"README.md": "Ossie 3\n"})
        self.assertEqual(clone.read("main", "README.md"), b"Ossie 3\n")
        self.assertEqual(clone.read(commit, "README.md"), b"Ossie 2\n")
        self.assertIn("+Ossie 3", clone.diff(base, "main", "README.md"))
        self.assertEqual(clone.counts(base, "main", "README.md"), (1, 1))

    def test_a_file_that_became_a_link(self):
        clone, _, commit = self.two(**{"core-spec/alias.md": "spec.md"})
        make.git(clone.path, "switch", "-q", "main")
        (clone.path / "core-spec/alias.md").unlink()
        (clone.path / "core-spec/alias.md").symlink_to("spec.md")
        after = make.commit(clone.path, {})
        self.assertEqual(clone.changed(commit, after, "core-spec/"), ["core-spec/alias.md"])

    def test_settings_of_the_user_do_not_matter(self):
        clone, base, commit = self.two(**{"README.md": "Ossie 2\n"})
        before = clone.diff(base, commit, "README.md")
        self.assertIn("+Ossie 2", before)
        make.write(clone.path, {".gitattributes": "* -diff\n", ".git/info/attributes": "* -diff\n"})
        for name, value in [
            ("diff.noprefix", "true"),
            ("diff.context", "0"),
            ("diff.external", "false"),
            ("color.ui", "always"),
            ("log.showSignature", "true"),
            ("core.abbrev", "12"),
            ("diff.algorithm", "patience"),
        ]:
            make.git(clone.path, "config", name, value)
        self.assertEqual(clone.diff(base, commit, "README.md"), before)
        self.assertEqual(clone.counts(base, commit, "README.md"), (1, 1))
        self.assertEqual(clone.commits(base, commit)[0][2], "Change 1")
        make.write(self.folder, {"home/git/attributes": "* -diff\n"})
        with mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": str(self.folder / "home")}):
            self.assertEqual(clone.diff(base, commit, "README.md"), before)

    def test_the_working_tree(self):
        path, hashes = make.ossie(self.folder / "ossie", [make.BASE_FILES])
        repository = Repository(path)
        self.assertFalse(repository.has_changes())
        make.write(path, {"README.md": "changed\n", "new.md": "new\n", "examples/minimal.yaml": None})
        self.assertTrue(repository.has_changes())
        self.assertEqual(repository.read(None, "README.md"), b"changed\n")
        self.assertIn("new.md", repository.files(None))
        self.assertNotIn("examples/minimal.yaml", repository.files(None))
        self.assertEqual(repository.read(hashes[0], "README.md"), b"Ossie\n")

    def test_untracked_files_are_changes_whatever_the_settings_are(self):
        path, _ = make.ossie(self.folder / "ossie", [make.BASE_FILES])
        make.git(path, "config", "status.showUntrackedFiles", "no")
        make.write(path, {"new.md": "new\n"})
        self.assertTrue(Repository(path).has_changes())
