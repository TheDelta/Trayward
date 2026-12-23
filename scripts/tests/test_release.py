"""scripts/release.py: version bumps, the CHANGELOG rewrite and release notes."""

import contextlib
import io
import os
import re
import subprocess
import sys
import tempfile
import unittest

# scripts/tests/ -> the repository
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
import release  # from scripts/, added to the path above

CHANGELOG = """# Changelog

Intro.

## [Unreleased]

### Fixed

- A fix.

## [1.0.0] - 2026-10-01

### Added

- Everything.

[Unreleased]: https://github.com/o/r/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/o/r/releases/tag/v1.0.0
"""
CARGO = """[package]
name = "app"
version = "{}"  # comment
repository = "https://github.com/o/r"

[dependencies.windows]
version = "0.62.2"
"""
LOCK = """[[package]]
name = "aaa"
version = "1.0.0"

[[package]]
name = "app"
version = "{}"
"""


class Bump(unittest.TestCase):
    def test_final_versions(self):
        for how, want in (("patch", "1.2.4"), ("minor", "1.3.0"), ("major", "2.0.0")):
            self.assertEqual(release.bump("1.2.3", how), want)

    def test_from_a_pre_release_like_npm(self):
        self.assertEqual(release.bump("1.0.0-rc.1", "patch"), "1.0.0")
        self.assertEqual(release.bump("1.0.0-rc.1", "minor"), "1.0.0")
        self.assertEqual(release.bump("1.0.0-rc.1", "major"), "1.0.0")
        self.assertEqual(release.bump("1.2.3-rc.1", "minor"), "1.3.0")

    def test_release_candidates(self):
        self.assertEqual(release.bump("1.0.0-rc.3", "rc"), "1.0.0-rc.4")
        self.assertEqual(release.bump("1.0.0-rc.9", "rc"), "1.0.0-rc.10")
        for current, how, want in (
            ("1.2.0", "prepatch", "1.2.1-rc.1"),
            ("1.2.0", "preminor", "1.3.0-rc.1"),
            ("1.2.0", "premajor", "2.0.0-rc.1"),
            ("1.0.0-rc.3", "prepatch", "1.0.1-rc.1"),
            ("1.0.0-rc.3", "preminor", "1.1.0-rc.1"),
            ("1.0.0-rc.3", "premajor", "2.0.0-rc.1"),
        ):
            with self.subTest(current=current, how=how):
                self.assertEqual(release.bump(current, how), want)

    def test_rc_needs_a_release_candidate(self):
        for current in ("1.2.0", "1.0.0-beta.1"):
            with self.subTest(current=current), self.assertRaises(SystemExit) as e:
                release.bump(current, "rc")
            self.assertIn("prepatch, preminor or premajor", str(e.exception))

    def test_exact_versions_must_be_newer(self):
        self.assertEqual(release.bump("1.0.0-rc.1", "1.0.0-rc.2"), "1.0.0-rc.2")
        for older in ("1.0.0-rc.1", "0.9.0", "1.0.0-beta.1"):
            with self.subTest(older=older), self.assertRaises(SystemExit):
                release.bump("1.0.0-rc.1", older)
        with self.assertRaises(SystemExit):
            release.bump("1.0.0", "v1.1")

    def test_precedence(self):
        ordered = ["1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-rc.2", "1.0.0-rc.10", "1.0.0", "1.0.1"]  # fmt: skip
        shuffled = ["1.0.1", "1.0.0-rc.10", "1.0.0-alpha", "1.0.0", "1.0.0-rc.2", "1.0.0-alpha.1"]  # fmt: skip
        self.assertEqual(sorted(shuffled, key=release.precedence), ordered)


class Releases(unittest.TestCase):
    """Whether a push to main or a tag releases, in a repository made for it."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = folder.name
        # Not the tester's own settings (signing, hooks).
        self.git("init", "-q", "-b", "main")
        self.commit("0.9.0", "feat: something")

    def git(self, *args):
        me = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]
        off = ["-c", "tag.gpgsign=false", "-c", "core.hooksPath=/dev/null"]
        done = subprocess.run(
            ["git", "-C", self.root, *me, *off, *args],  # noqa: S607  # git from PATH
            capture_output=True,
            text=True,
            check=True,
        )
        return done.stdout.strip()

    def commit(self, version, title):
        with open(os.path.join(self.root, "Cargo.toml"), "w", newline="\n") as f:
            f.write(CARGO.format(version))
        self.git("add", "Cargo.toml")
        self.git("commit", "-q", "--allow-empty", "-m", title)
        return self.git("rev-parse", "HEAD")

    def on_main(self, before, message):
        return release.is_release(self.root, "branch", "main", before, message)[0]

    def test_the_release_commit_releases_once(self):
        before = self.git("rev-parse", "HEAD")
        title = "chore(release): v1.0.0"
        self.commit("1.0.0", title)
        self.assertTrue(self.on_main(before, title))
        self.assertTrue(self.on_main(before, title + " (#12)\r\n\nNotes"))
        # Another title, or one that only starts like it.
        self.assertFalse(self.on_main(before, "chore: bump the version"))
        self.assertFalse(self.on_main(before, title + "0"))
        self.assertFalse(self.on_main(before, ""))
        for odd in ["", "main", "--help", before[:12]]:
            self.assertFalse(self.on_main(odd, title), odd)
        # Nothing to compare with: a new branch, or a commit that's gone.
        self.assertFalse(self.on_main("0" * 40, title))
        self.assertFalse(self.on_main("", title))
        self.git("tag", "v1.0.0")
        self.assertFalse(self.on_main(before, title), "tagged")

    def test_an_unchanged_version_releases_only_the_first_time(self):
        before = self.git("rev-parse", "HEAD")
        title = "chore(release): v0.9.0"
        self.commit("0.9.0", title)
        self.assertTrue(self.on_main(before, title), "the first release")
        self.git("tag", "v0.8.0", before)
        self.assertFalse(self.on_main(before, title))
        self.commit("0.9.1", "chore(release): v0.9.1")
        self.assertTrue(self.on_main(before, "chore(release): v0.9.1"))

    def test_a_tag_releases_its_own_version_only(self):
        self.assertTrue(release.is_release(self.root, "tag", "v0.9.0")[0])
        with self.assertRaises(SystemExit) as wrong:
            release.is_release(self.root, "tag", "v1.0.0")
        self.assertIn("::error::", str(wrong.exception))

    def test_refuses_what_is_tagged_or_empty(self):
        self.assertIsNone(release.refused("1.2.0", False, []))
        self.assertIn("already", release.refused("1.2.0", True, []))
        self.assertIn("v1.1.0", release.refused("1.2.0", False, ["v1.1.0"]))
        # The candidate becomes final; another version, or the next candidate, doesn't.
        self.assertIsNone(release.refused("1.2.0", False, ["v1.2.0-rc.2"]))
        self.assertIsNotNone(release.refused("1.3.0", False, ["v1.2.0-rc.2"]))
        self.assertIsNotNone(release.refused("1.2.0-rc.3", False, ["v1.2.0-rc.2"]))

    def test_the_commands_the_workflows_run(self):
        script = os.path.join(ROOT, "scripts", "release.py")

        def run(*args):
            return subprocess.run(
                [sys.executable, script, "--root", self.root, *args],
                capture_output=True,
                text=True,
                check=False,
            )

        said = run("is-release", "tag", "v0.9.0", "--before", "", "--message", "")
        self.assertEqual(said.stdout.split(), ["version=0.9.0", "release=true"])
        self.assertEqual(run("can-release", "1.0.0").returncode, 0)
        self.git("tag", "v0.9.0")
        refused = run("can-release", "1.0.0")
        self.assertEqual((refused.returncode, "::error::" in refused.stdout), (1, True))


class Prepare(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = tmp.name

    def files(self, version, changelog=CHANGELOG):
        for name, text in ((release.VERSION_FILE, CARGO.format(version)),
                           (release.LOCK_FILE, LOCK.format(version)),
                           ("CHANGELOG.md", changelog)):  # fmt: skip
            release.write(self.root, name, text)

    def read(self, name):
        with open(os.path.join(self.root, name), encoding="utf-8") as f:
            return f.read()

    def test_final_release(self):
        self.files("1.0.0")
        self.assertEqual(release.prepare(self.root, "minor"), ("1.0.0", "1.1.0"))
        self.assertEqual(release.current_version(self.root), "1.1.0")
        text = self.read("CHANGELOG.md")
        # A new [Unreleased] with the hints for the next release
        self.assertRegex(
            text,
            r"## \[Unreleased\]\n\n<!--[^>]*-->\n\n## \[1\.1\.0\] - \d{4}-\d\d-\d\d\n",
        )
        links = re.findall(r"^\[[^\]]+\]: .*$", text, re.M)
        self.assertEqual(links, [
            "[Unreleased]: https://github.com/o/r/compare/v1.1.0...HEAD",
            "[1.1.0]: https://github.com/o/r/compare/v1.0.0...v1.1.0",
            "[1.0.0]: https://github.com/o/r/releases/tag/v1.0.0",
        ])  # fmt: skip
        self.assertEqual(release.notes(self.root, "1.1.0"), "### Fixed\n\n- A fix.")
        self.assertIn("comment", self.read(release.VERSION_FILE))  # the rest of the line stays
        self.assertIn('version = "0.62.2"', self.read(release.VERSION_FILE))  # not a dependency's
        self.assertIn('name = "aaa"\nversion = "1.0.0"', self.read(release.LOCK_FILE))
        self.assertIn('name = "app"\nversion = "1.1.0"', self.read(release.LOCK_FILE))

    def test_the_linux_packages_get_final_versions(self):
        self.files("1.0.0")
        spec = "Name: trayward\nVersion:        1.0.0\nRelease: 1\nBuildRequires: cargo >= 1.85\n"
        release.write(self.root, "packaging/rpm/trayward.spec", spec)
        release.write(self.root, "packaging/arch/PKGBUILD", "pkgname=x\npkgver=1.0.0\npkgrel=1\n")
        release.prepare(self.root, "1.1.0-rc.1")
        self.assertIn("Version:        1.0.0\n", self.read("packaging/rpm/trayward.spec"))
        release.prepare(self.root, "1.1.0")
        self.assertEqual(
            self.read("packaging/rpm/trayward.spec"),
            spec.replace("Version:        1.0.0", "Version:        1.1.0"),
        )
        self.assertIn("pkgver=1.1.0\npkgrel=1\n", self.read("packaging/arch/PKGBUILD"))

    def test_the_add_on_gets_the_same_version(self):
        self.files("1.0.0")
        crate = '[package]\nname = "trayward-ci"\nversion = "0.1.0"\n\n[dependencies]\n'
        lock = (
            '[[package]]\nname = "serde"\nversion = "0.1.0"\n\n'
            '[[package]]\nname = "trayward-ci"\nversion = "0.1.0"\n'
        )
        release.write(self.root, "addons/trayward-ci/Cargo.toml", crate)
        release.write(self.root, "addons/trayward-ci/Cargo.lock", lock)
        for version in ("1.1.0-rc.1", "1.1.0"):  # a candidate too
            release.set_version(self.root, version)
            self.assertEqual(release.current_version(self.root), version)
            self.assertEqual(
                self.read("addons/trayward-ci/Cargo.toml"), crate.replace("0.1.0", version)
            )
            self.assertEqual(
                self.read("addons/trayward-ci/Cargo.lock"),
                lock.replace(
                    '"trayward-ci"\nversion = "0.1.0"', f'"trayward-ci"\nversion = "{version}"'
                ),
            )

    def test_says_which_crate_has_no_version(self):
        self.files("1.0.0")
        release.write(
            self.root, "addons/trayward-ci/Cargo.toml", '[package]\nname = "trayward-ci"\n'
        )
        with self.assertRaisesRegex(SystemExit, "addons/trayward-ci/Cargo.toml has no version"):
            release.set_version(self.root, "1.1.0")

    def test_a_pre_release_keeps_its_lines_under_unreleased(self):
        self.files("1.0.0")
        release.prepare(self.root, "1.1.0-rc.1")
        self.assertEqual(self.read("CHANGELOG.md"), CHANGELOG)
        self.assertEqual(release.notes(self.root, "1.1.0-rc.1"), "### Fixed\n\n- A fix.")

    def test_the_bump_fits_the_notes(self):
        for version, last, heading, warned in (
            ("1.0.1", "1.0.0", "🐛 Fixes", False),
            ("1.0.1", "1.0.0", "🚀 Features", True),
            ("1.1.0", "1.0.0", "🚀 Features", False),
            ("1.1.0", "1.0.0", "⚠️ Breaking changes", True),
            ("2.0.0", "1.0.0", "⚠️ Breaking changes", False),
            ("0.2.0", "0.1.0", "⚠️ Breaking changes", False),  # before 1.0: minor
            ("0.1.1", "0.1.0", "⚠️ Breaking changes", True),
            ("1.1.0-rc.1", "1.0.0", "⚠️ Breaking changes", False),  # candidates: not checked
        ):
            with self.subTest(version=version, last=last, heading=heading):
                text = CHANGELOG.replace("1.0.0", last).replace("### Fixed", f"### {heading}")
                if "-" not in version:
                    text = text.replace(
                        "## [Unreleased]", f"## [Unreleased]\n\n## [{version}] - 2026-11-01"
                    )
                self.files(version, text)
                warning = release.check_bump(self.root, version)
                self.assertEqual(bool(warning), warned, warning)
        self.files("0.1.0", CHANGELOG.replace("## [1.0.0] - 2026-10-01", "## [0.1.0] - 2026-10-01"))
        self.assertEqual(release.check_bump(self.root, "0.1.0"), "")  # the first release

    def test_nothing_to_release(self):
        self.files("1.0.0", CHANGELOG.replace("### Fixed\n\n- A fix.\n\n", ""))
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            release.prepare(self.root, "patch")

    def test_notes_for_an_unknown_version(self):
        self.files("1.0.0")
        with self.assertRaises(SystemExit):
            release.notes(self.root, "3.0.0")

    def test_the_real_files_work(self):
        for name in (release.VERSION_FILE, "CHANGELOG.md"):
            release.write(self.root, name, release.read(ROOT, name))
        version = release.current_version(self.root)
        text = release.read(self.root, "CHANGELOG.md")
        if f"## [{version}]" in text:
            self.assertTrue(release.notes(self.root, version))
        else:  # before the first release
            self.assertTrue(release.section(text, "Unreleased"))
        self.assertTrue(release.repo_url(self.root).startswith("https://github.com/"))
        # The add-on is released with the app, under its version
        addon = release.package_field(
            release.read(ROOT, "addons/trayward-ci/Cargo.toml"), "version"
        )
        self.assertEqual(addon.group(1), version)

    def test_one_rust_builds_everything_published(self):
        rust = {
            name: re.findall(
                r'^  RUST: "([^"]+)"$', release.read(ROOT, f".github/workflows/{name}.yaml"), re.M
            )
            for name in ("release", "linux-packages", "trayward-ci")
        }
        self.assertEqual(len(rust["release"]), 1)
        self.assertEqual(set(map(tuple, rust.values())), {tuple(rust["release"])}, rust)

    def test_the_first_release_may_keep_the_version(self):
        self.assertEqual(release.bump("0.1.0", "0.1.0", first=True), "0.1.0")
        self.assertEqual(release.bump("0.1.0", "1.0.0", first=True), "1.0.0")
        with self.assertRaises(SystemExit):
            release.bump("0.1.0", "0.1.0")


if __name__ == "__main__":
    unittest.main()
