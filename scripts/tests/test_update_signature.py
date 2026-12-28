"""Tests of scripts/update_signature.py, with keys made for each run and the real openssl."""

import contextlib
import hashlib
import io
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

import release
import update_signature as us

ROOT = Path(__file__).resolve().parents[2]


def openssl(*args):
    return subprocess.run(
        ["openssl", *map(str, args)],  # noqa: S607  # openssl from PATH
        capture_output=True,
        check=True,
    ).stdout


def new_key():
    return openssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256").decode()


# Signing reads the key from /dev/stdin, which Windows' openssl can't. CI's Linux has openssl: a
# missing one fails there instead
@unittest.skipIf(sys.platform == "win32", "SKIPPED: signing runs on Linux")
@unittest.skipUnless(shutil.which("openssl") or os.environ.get("CI"), "SKIPPED: no openssl")
class Signature(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.private = {name: new_key() for name in ("current", "spare", "stranger")}

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.dir = Path(folder.name)
        self.keys = self.dir / "keys"
        self.keys.mkdir()
        for name in ("current", "spare"):
            private = self.dir / f"{name}.key"
            private.write_text(self.private[name], encoding="utf-8")
            openssl("pkey", "-in", private, "-pubout", "-out", self.keys / f"{name}.pem")
        self.exe = self.dir / "trayward.exe"
        self.exe.write_bytes(b"MZ the exe")
        self.manifest = self.dir / us.MANIFEST

    def sign(self, key="current", version="1.2.0"):
        secret = self.private.get(key, key)
        with mock.patch.dict(os.environ, {us.KEY_VARIABLE: secret}):
            by = us.sign(version, [self.exe], self.dir, self.keys)
            self.assertNotIn(us.KEY_VARIABLE, os.environ)
        return by

    def verify(self, version="1.2.0"):
        return us.verify(version, [self.exe], self.manifest, self.keys)

    def refuses(self, why, call, *args, **kwargs):
        with self.assertRaises(SystemExit) as end:
            call(*args, **kwargs)
        self.assertIn(why, str(end.exception))
        self.assertNotIn("PRIVATE", str(end.exception))

    def test_signs_with_the_key_in_use_or_the_spare(self):
        for name in ("current", "spare"):
            self.assertEqual(self.sign(name).name, f"{name}.pem")
            self.assertEqual(self.verify().name, f"{name}.pem")

    def test_the_format_stays(self):
        self.sign()
        digest = hashlib.sha256(b"MZ the exe").hexdigest()
        self.assertEqual(
            self.manifest.read_bytes().decode(),
            f"trayward-update 1\nversion 1.2.0\nfile {digest} 10 trayward.exe\n",
        )

    def test_refuses_a_key_nobody_would_accept(self):
        self.refuses("none of the public keys", self.sign, "stranger")
        self.refuses("couldn't sign", self.sign, "not a key")
        self.refuses("is empty", self.sign, " ")

    def test_refuses_a_key_with_a_passphrase(self):
        private = self.dir / "current.key"
        locked = openssl("pkey", "-in", private, "-aes-256-cbc", "-passout", "pass:secret")
        self.refuses("no passphrase", self.sign, locked.decode())

    def test_refuses_another_version_or_file(self):
        self.sign()
        self.refuses("not for version 1.3.0", self.verify, "1.3.0")
        self.exe.write_bytes(b"MZ another")
        self.refuses("not for this trayward.exe", self.verify)

    def test_refuses_a_changed_text(self):
        self.sign()
        text = self.manifest.read_text(encoding="utf-8").replace("1.2.0", "1.3.0")
        self.manifest.write_text(text, encoding="utf-8", newline="\n")
        self.refuses("not signed", self.verify, "1.3.0")

    def test_refuses_odd_versions_and_names(self):
        self.refuses("Not a version", self.sign, version="1.2")
        odd = self.dir / "tray ward.exe"
        odd.write_bytes(b"x")
        self.refuses("name may have only", us.manifest, "1.2.0", [odd])

    def test_the_commands_the_workflow_runs(self):
        out = io.StringIO()
        with (
            mock.patch.object(us.sign, "__defaults__", (self.keys,)),
            mock.patch.object(us.verify, "__defaults__", (self.keys,)),
            mock.patch.dict(os.environ, {us.KEY_VARIABLE: self.private["current"]}),
            contextlib.redirect_stdout(out),
        ):
            us.main(["sign", "1.2.0", str(self.exe), "--out", str(self.dir)])
            us.main(["verify", "1.2.0", str(self.exe), "--manifest", str(self.manifest)])
        self.assertEqual(out.getvalue().count("✓"), 2)

    def test_says_when_openssl_is_missing(self):
        with mock.patch.object(us.subprocess, "run", side_effect=FileNotFoundError):
            self.refuses("isn't installed", us.openssl, "version")

    def test_the_keys_in_the_repository_are_public_p256_keys(self):
        for path in us.KEYS.iterdir():
            text = path.read_text(encoding="utf-8")
            self.assertNotIn("PRIVATE", text, path.name)
            if path.suffix == ".pem":
                about = openssl("pkey", "-pubin", "-in", path, "-noout", "-text").decode()
                self.assertIn("prime256v1", about, path.name)


class Workflow(unittest.TestCase):
    def test_only_the_signing_job_gets_the_key(self):
        text = release.read(str(ROOT), ".github/workflows/release.yaml")
        jobs = re.split(r"^  (?=[a-z]+:$)", text.split("\njobs:\n")[1], flags=re.M)
        with_key = [job.split(":")[0] for job in jobs if f"secrets.{us.KEY_VARIABLE}" in job]
        self.assertEqual(with_key, ["sign"])
        sign = next(job for job in jobs if job.startswith("sign:"))
        self.assertIn("environment: release-signing", sign)

    def test_the_add_on_is_signed_and_checked_with_the_exe(self):
        # Trayward starts trayward-ci.exe only when the signed text names it (core/src/addon.rs)
        text = release.read(str(ROOT), ".github/workflows/release.yaml")
        self.assertIn('files+=("$RUNNER_TEMP/exe/trayward-ci.exe")', text)
        self.assertIn('files+=("$RUNNER_TEMP/dist/addon/trayward-ci.exe")', text)
        addon = release.read(str(ROOT), ".github/workflows/trayward-ci.yaml")
        self.assertIn("name: trayward-ci-${{ matrix.system }}", addon)
        self.assertIn("- system: windows", addon)


if __name__ == "__main__":
    unittest.main()
