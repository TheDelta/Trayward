#!/usr/bin/env python3
"""Signs what an update installs, and checks it (the Release workflow, and by hand).

    python scripts/update_signature.py sign 1.2.0 trayward.exe --out dist
    python scripts/update_signature.py verify 1.2.0 trayward.exe --manifest dist/trayward-update.txt

`sign` writes `trayward-update.txt`, which names the version and each file with its SHA-256 sum and
size, and `trayward-update.txt.sig`, its signature: ECDSA P-256 over SHA-256, as DER, made with the
private key in the environment variable UPDATE_SIGNING_KEY (PEM). `verify` checks the signature
with the public keys in `assets/update-keys/`, then the version and the files. One of the keys is
enough: the folder holds the one in use and a spare. It signs only with a key whose public half is
there, since nothing would accept the signature otherwise.

The format is a contract with every published version that updates itself: the first line names it,
and lines a version doesn't know are left alone. Keys and why: docs/maintenance.md, "Signed updates".
Needs the `openssl` program.
"""

import argparse
import hashlib
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import release  # scripts/release.py, next to this script

KEYS = Path(__file__).resolve().parent.parent / "assets" / "update-keys"
MANIFEST = "trayward-update.txt"
FORMAT = "trayward-update 1"
SECRET = "UPDATE_SIGNING_KEY"  # noqa: S105  # the variable's name
FILE_LINE = re.compile(r"file ([0-9a-f]{64}) (\d+) ([A-Za-z0-9._-]+)")


def openssl(*args):
    """Runs openssl. What it prints is shown only by the caller, and never holds a key."""
    try:
        return subprocess.run(  # noqa: S603  # no shell; files and versions the caller names
            ["openssl", *map(str, args)],  # noqa: S607  # openssl from PATH
            capture_output=True,
            check=False,
        )
    except FileNotFoundError:
        sys.exit("openssl isn't installed (Git for Windows and every Linux bring it)")


def file_line(path):
    data = Path(path).read_bytes()
    return f"file {hashlib.sha256(data).hexdigest()} {len(data)} {Path(path).name}"


def manifest(version, files):
    release.parse(version)
    lines = [FORMAT, f"version {version}", *map(file_line, files)]
    if not all(FILE_LINE.fullmatch(line) for line in lines[2:]):
        sys.exit("A file's name may have only letters, digits, dots, dashes and underscores")
    return "\n".join(lines) + "\n"


def signed_by(path, signature, keys):
    """The public key in `keys` that made `signature` of the file `path`, or None."""
    for key in sorted(Path(keys).glob("*.pem")):
        if (
            openssl("dgst", "-sha256", "-verify", key, "-signature", signature, path).returncode
            == 0
        ):
            return key
    return None


def sign(version, files, out, keys=KEYS):
    # Taken out of the environment: no program started from here gets it that way
    secret = os.environ.pop(SECRET, "").strip()
    if not secret:
        sys.exit(f"{SECRET} is empty: the environment `release-signing` needs it as a secret")
    path = Path(out) / MANIFEST
    signature = Path(f"{path}.sig")
    path.write_text(manifest(version, files), encoding="utf-8", newline="\n")
    # openssl reads a key from a file only: in a folder nobody else can read, gone right after
    with tempfile.TemporaryDirectory() as folder:
        key = Path(folder) / "key.pem"
        key.touch(mode=0o600)
        key.write_text(secret + "\n", encoding="utf-8", newline="\n")
        # -passin: a key with a passphrase fails here instead of waiting for someone to type it
        made = openssl("dgst", "-sha256", "-sign", key, "-passin", "pass:", "-out", signature, path)
    if made.returncode != 0:
        sys.exit(f"openssl couldn't sign with {SECRET}: is it a private key in PEM, no passphrase?")
    by = signed_by(path, signature, keys)
    if by is None:
        sys.exit(f"{SECRET} belongs to none of the public keys in {keys}")
    return by


def verify(version, files, path, keys=KEYS):
    by = signed_by(path, f"{path}.sig", keys)
    if by is None:
        sys.exit(f"{path}: not signed by one of the keys in {keys}")
    lines = Path(path).read_text(encoding="utf-8").splitlines()
    if lines[:2] != [FORMAT, f"version {version}"]:
        sys.exit(f"{path}: signed, but not for version {version}")
    for file in files:
        if file_line(file) not in lines[2:]:
            sys.exit(f"{path}: signed, but not for this {Path(file).name}")
    return by


def main(argv=None):
    parser = argparse.ArgumentParser(description="Signs what an update installs, and checks it.")
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("sign", "verify"):
        command = commands.add_parser(name)
        command.add_argument("version")
        command.add_argument("files", nargs="+")
        if name == "sign":
            command.add_argument("--out", default=".", help="the folder it writes to")
        else:
            command.add_argument("--manifest", default=MANIFEST)
    args = parser.parse_args(argv)
    if args.command == "sign":
        by = sign(args.version, args.files, args.out)
        print(f"✓ signed {args.version} with the key of {by.name}")
    else:
        by = verify(args.version, args.files, args.manifest)
        print(f"✓ {args.version} is signed with the key of {by.name}")


if __name__ == "__main__":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    main()
