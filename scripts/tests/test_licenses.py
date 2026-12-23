"""Tests of scripts/licenses.py: which crates count, and how their texts are put together."""

import contextlib
import io
import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

import licenses


def package(name, folder, version="1.0.0"):
    own = name.startswith("trayward")
    return {
        "source": None if own else "registry+https://github.com/rust-lang/crates.io-index",
        "id": f"{name} {version}",
        "name": name,
        "version": version,
        "license": "MIT",
        "repository": f"https://example.com/{name}",
        "manifest_path": os.path.join(folder, name, "Cargo.toml"),
    }


def dep(package_id, *kinds):
    return {"pkg": package_id, "dep_kinds": [{"kind": kind} for kind in kinds]}


class Crates(unittest.TestCase):
    def test_takes_what_the_exe_is_built_from(self):
        names = [
            "trayward",
            "trayward-core",
            "used",
            "deeper",
            "builder",
            "tests-only",
            "other-apps",
        ]
        meta = {
            "packages": [package(name, "x") for name in names],
            "workspace_members": ["trayward 1.0.0", "trayward-core 1.0.0"],
            "resolve": {
                "nodes": [
                    {
                        "id": "trayward 1.0.0",
                        "deps": [
                            dep("trayward-core 1.0.0", None),
                            dep("used 1.0.0", None),
                            dep("builder 1.0.0", "build"),
                            dep("tests-only 1.0.0", "dev"),
                        ],
                    },
                    # The workspace's own crate isn't listed, what it uses is
                    {"id": "trayward-core 1.0.0", "deps": [dep("deeper 1.0.0", None, "dev")]},
                    {"id": "used 1.0.0", "deps": []},
                    {"id": "deeper 1.0.0", "deps": []},
                    {"id": "builder 1.0.0", "deps": []},
                    {"id": "tests-only 1.0.0", "deps": [dep("other-apps 1.0.0", None)]},
                    {"id": "other-apps 1.0.0", "deps": []},
                ]
            },
        }
        self.assertEqual([p["name"] for p in licenses.crates(meta)], ["builder", "deeper", "used"])

    def test_takes_an_add_ons_crates_of_both_systems_once(self):
        def meta(*used):
            names = ["trayward-ci", "trayward-core", *used]
            nodes = [
                {"id": "trayward-ci 1.0.0", "deps": [dep("trayward-core 1.0.0", None)]},
                # The core is another workspace's, and Trayward's own all the same
                {"id": "trayward-core 1.0.0", "deps": [dep(f"{n} 1.0.0", None) for n in used]},
                *({"id": f"{n} 1.0.0", "deps": []} for n in used),
            ]
            return {
                "packages": [package(name, "x") for name in names],
                "workspace_members": ["trayward-ci 1.0.0"],
                "resolve": {"nodes": nodes},
            }

        found = licenses.every_crate(
            [meta("windows", "serde"), meta("serde", "dbus")], "trayward-ci"
        )
        self.assertEqual([p["name"] for p in found], ["dbus", "serde", "windows"])


class Texts(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def crate(self, name, files):
        os.makedirs(os.path.join(self.dir.name, name))
        for file, text in files.items():
            with open(
                os.path.join(self.dir.name, name, file), "w", encoding="utf-8", newline=""
            ) as f:
                f.write(text)
        return package(name, self.dir.name)

    def test_reads_license_files_however_they_are_named(self):
        crate = self.crate(
            "a",
            {
                "LICENSE-MIT": "MIT text  \r\nsecond line\r\n\r\n",
                "license-apache-2.0": "Apache text\n",
                "COPYING": "Copying\n",
                "Cargo.toml": "",
                "README.md": "not a license",
                "licenses.rs": "code",
            },
        )
        self.assertEqual(
            licenses.texts(crate),
            [
                ("COPYING", "Copying\n"),
                ("license-apache-2.0", "Apache text\n"),
                ("LICENSE-MIT", "MIT text\nsecond line\n"),
            ],
        )

    def test_a_crate_without_a_file_has_none(self):
        self.assertEqual(licenses.texts(self.crate("bare", {"Cargo.toml": ""})), [])

    def test_the_same_text_is_printed_once(self):
        a = self.crate("a", {"LICENSE-APACHE": "Apache text\r\n", "LICENSE-MIT": "MIT, a's\n"})
        b = self.crate("b", {"LICENSE-APACHE": "Apache text\n"})
        text = licenses.render([(a, licenses.texts(a)), (b, licenses.texts(b))])
        self.assertIn("a 1.0.0: MIT, https://example.com/a\n", text)
        self.assertEqual(text.count("Apache text"), 1)
        self.assertIn("From: a 1.0.0, b 1.0.0\n", text)
        self.assertIn("From: a 1.0.0\n", text)
        self.assertNotIn("\r", text)
        self.assertTrue(text.endswith("MIT, a's\n"))


class Products(unittest.TestCase):
    """What the command makes for each of its programs, with made-up crates."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.asked = []

    def metadata(self, root, target):
        self.asked.append((os.path.relpath(root, self.dir.name), target))
        used = "windows" if "windows" in target else "dbus"
        apps = ["trayward", "trayward-linux", "trayward-ci"]
        os.makedirs(os.path.join(self.dir.name, used), exist_ok=True)
        if used != self.bare:
            with open(os.path.join(self.dir.name, used, "LICENSE"), "w", encoding="utf-8") as f:
                f.write(f"{used}'s license\n")
        return {
            "packages": [package(name, self.dir.name) for name in [*apps, used]],
            "workspace_members": [f"{name} 1.0.0" for name in apps],
            "resolve": {
                "nodes": [
                    *({"id": f"{app} 1.0.0", "deps": [dep(f"{used} 1.0.0", None)]} for app in apps),
                    {"id": f"{used} 1.0.0", "deps": []},
                ]
            },
        }

    def run_main(self, *args, bare=None):
        """The file written, or how it ended; `bare`: a crate without a license file."""
        self.bare = bare
        out = os.path.join(self.dir.name, "out.txt")
        argv = ["licenses.py", "--root", self.dir.name, "--out", out, *args]
        quiet = contextlib.redirect_stdout(io.StringIO())
        errors = contextlib.redirect_stderr(io.StringIO())
        with (
            mock.patch.object(licenses, "metadata", self.metadata),
            mock.patch.object(sys, "argv", argv),
            quiet,
            errors,
        ):
            licenses.main()
        with open(out, encoding="utf-8") as f:
            return f.read()

    def test_the_exe_and_the_linux_programs(self):
        text = self.run_main()
        self.assertIn("trayward.exe is built", text)
        self.assertIn("windows's license", text)
        text = self.run_main("--linux")
        self.assertIn("trayward and trayward-gtk are built", text)
        self.assertNotIn("windows", text)
        self.assertEqual(self.asked, [(".", licenses.WINDOWS), (".", licenses.LINUX)])

    def test_the_add_on_has_one_file_for_both_systems(self):
        text = self.run_main("--addon")
        self.assertIn("trayward-ci (for Windows and for Linux) is built", text)
        self.assertIn("windows's license", text)
        self.assertIn("dbus's license", text)
        folder = os.path.join("addons", "trayward-ci")
        self.assertEqual(self.asked, [(folder, licenses.WINDOWS), (folder, licenses.LINUX)])

    def test_fails_on_a_crate_without_a_license_and_on_two_programs(self):
        with self.assertRaisesRegex(SystemExit, r"dbus 1\.0\.0 \(add it to EXTRA"):
            self.run_main("--addon", bare="dbus")
        with self.assertRaises(SystemExit):
            self.run_main("--addon", "--linux")


if __name__ == "__main__":
    unittest.main()
