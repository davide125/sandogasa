# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Tests for debusine_add_repo.py:
`python3 -m unittest discover -s contrib/debusine-add-repo`."""

import lzma
import os
import shutil
import subprocess
import urllib.error
import tempfile
import unittest
from contextlib import redirect_stdout
from io import StringIO
from unittest import mock

import debusine_add_repo as d

KEY = """\
 -----BEGIN PGP PUBLIC KEY BLOCK-----
 .
 mDMEas+YhRYJKwYBBAHaRw8BAQdAQSCSaU0AJknKKxOXFHhmFNyXuwIdimz3YFjB
 V52su2G0MUFyY2hpdmUgc2lnbmluZyBrZXkgZm9yIGRlYmlhbi9yLW1pY2hlbGlu
 LWRicmFuY2iIkAQTFgoAOBYhBPGvxnoYayLDF5IMbCln3a/TPx/zBQJqz5iFAhsD
 BQsJCAcCBhUKCQgLAgQWAgMBAh4BAheAAAoJECln3a/TPx/z9MQA/jHzy7EC4krs
 +HFyPYTrVLI3tGPX+q5dhnJVUtIL3FtnAQCkL8QheeRB/S/Hykizau9/mrzM39Tt
 ROzjKe2/LIr9AQ==
 =ZUUl
 -----END PGP PUBLIC KEY BLOCK-----
"""


def stanza(suite):
    return (
        "Types: deb\n"
        "URIs: https://deb.debusine.debian.net/debian/r-michelin-dbranch\n"
        f"Suites: {suite}\n"
        "Components: main\n"
        "Signed-By:\n" + KEY
    )


def page(*suites):
    """A workspace page trimmed to what matters, as Debusine renders it
    (2026-12-02): a <pre><code> block per suite inside the suites div,
    and <code> elsewhere on the page that must be ignored."""
    items = "".join(
        f'<li><p><a href="#">{s}</a>: </p><pre><code>{stanza(s)}</code></pre></li>'
        for s in suites
    )
    return (
        "<html><body><p><code>not a stanza</code></p>"
        '<div id="workspace-archive-suites"><p>The archive contains:</p>'
        f"<ul>{items}</ul><div><p>nested</p></div></div>"
        "<h2>Workflow templates</h2><div><code>Suites: elsewhere\nURIs: x</code></div>"
        "</body></html>"
    )


class Stanzas(unittest.TestCase):
    def test_one_stanza_per_suite_from_the_suites_div_only(self):
        found = d.stanzas(page("sid-dbranch", "trixie-dbranch"))
        self.assertEqual(sorted(found), ["sid-dbranch", "trixie-dbranch"])
        self.assertEqual(found["sid-dbranch"], stanza("sid-dbranch"))

    def test_a_page_without_an_archive_has_none(self):
        self.assertEqual(d.stanzas("<html><body><p>no archive</p></body></html>"), {})

    def test_field_reads_single_line_fields(self):
        s = stanza("sid-dbranch")
        self.assertEqual(d.field(s, "Suites"), "sid-dbranch")
        self.assertEqual(d.field(s, "Components"), "main")
        self.assertIsNone(d.field(s, "Architectures"))


class PickSuite(unittest.TestCase):
    def test_the_only_suite_or_the_named_one(self):
        one = {"sid-dbranch": "x"}
        self.assertEqual(d.pick_suite(one, None), "sid-dbranch")
        two = {"sid-dbranch": "x", "trixie-dbranch": "y"}
        self.assertEqual(d.pick_suite(two, "trixie-dbranch"), "trixie-dbranch")

    def test_several_suites_need_a_choice(self):
        with self.assertRaises(SystemExit) as e:
            d.pick_suite({"b": "x", "a": "y"}, None)
        self.assertIn("pick one with --suite: a, b", str(e.exception))

    def test_an_unknown_suite_or_no_archive_is_an_error(self):
        with self.assertRaises(SystemExit) as e:
            d.pick_suite({"sid-dbranch": "x"}, "bookworm")
        self.assertIn("no suite bookworm; the workspace has: sid-dbranch", str(e.exception))
        with self.assertRaises(SystemExit) as e:
            d.pick_suite({}, None)
        self.assertIn("lists no archive suites", str(e.exception))


class Key(unittest.TestCase):
    def test_the_inline_key_is_unfolded(self):
        key = d.signing_key(stanza("sid-dbranch"))
        self.assertTrue(key.startswith("-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nmDMEas"))
        self.assertTrue(key.endswith("-----END PGP PUBLIC KEY BLOCK-----\n"))
        self.assertIsNone(d.signing_key("Types: deb\nSuites: x\n"))

    @unittest.skipUnless(shutil.which("gpg"), "gpg not installed")
    def test_fingerprint_of_the_published_key(self):
        key = d.signing_key(stanza("sid-dbranch"))
        self.assertEqual(d.fingerprints(key), ["F1AFC67A186B22C317920C6C2967DDAFD33F1FF3"])

    def test_no_gpg_says_so(self):
        with mock.patch.object(d.shutil, "which", return_value=None):
            self.assertIn("install gpg", d.fingerprints("key"))

    def test_a_gpg_that_fails_says_so(self):
        failed = mock.Mock(returncode=2, stdout="", stderr="invalid option")
        with mock.patch.object(d.shutil, "which", return_value="/usr/bin/gpg"), mock.patch.object(
            d.subprocess, "run", return_value=failed
        ):
            self.assertEqual(
                d.fingerprints("key"), "gpg could not read the signing key: invalid option"
            )

    def test_fingerprints_compare_without_spaces_or_case(self):
        self.assertEqual(
            d.normalize_fingerprint("f1af c67a 186b"), "F1AFC67A186B"
        )


class Files(unittest.TestCase):
    def test_pin_matches_the_suite_by_codename(self):
        self.assertEqual(
            d.pin("sid-dbranch"),
            "# Written by debusine-add-repo.\nPackage: *\n"
            "Pin: release n=sid-dbranch\nPin-Priority: 100\n",
        )

    def test_paths_are_named_after_the_workspace(self):
        self.assertEqual(
            d.paths("r-michelin-dbranch"),
            (
                "/etc/apt/sources.list.d/debusine-r-michelin-dbranch.sources",
                "/etc/apt/preferences.d/debusine-r-michelin-dbranch.pref",
            ),
        )

    def test_packages_index_and_names(self):
        # Debusine serves the index xz-compressed only (the plain
        # Packages answered 404 on 2026-12-02).
        self.assertEqual(
            d.packages_url(stanza("sid-dbranch"), "sid-dbranch", "amd64"),
            "https://deb.debusine.debian.net/debian/r-michelin-dbranch"
            "/dists/sid-dbranch/main/binary-amd64/Packages.xz",
        )
        index = "Package: dbranch\nVersion: 1\n\nPackage: librust-a-dev\n\nPackage: dbranch\n"
        self.assertEqual(d.package_names(index), ["dbranch", "librust-a-dev"])

    def test_read_a_missing_file(self):
        self.assertIsNone(d.read("/nonexistent/debusine-add-repo"))


class Writing(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.dir)
        self.path = os.path.join(self.dir, "x.sources")

    def write(self, text, dry_run=True):
        out = StringIO()
        with redirect_stdout(out):
            changed = d.write(d.Runner(dry_run), self.path, text)
        return changed, out.getvalue()

    def test_a_new_file_is_installed_with_its_command_shown(self):
        changed, out = self.write(d.MARKER + "A\n")
        self.assertTrue(changed)
        self.assertIn(f"install -m 644 /dev/stdin {self.path}\n", out)
        self.assertIn("  with this as its standard input:\n    # Written by", out)

    def test_a_matching_file_is_left_alone(self):
        with open(self.path, "w") as f:
            f.write(d.MARKER + "A\n")
        changed, out = self.write(d.MARKER + "A\n")
        self.assertFalse(changed)
        self.assertIn("is up to date", out)

    def test_a_changed_file_is_replaced(self):
        with open(self.path, "w") as f:
            f.write(d.MARKER + "old key\n")
        changed, out = self.write(d.MARKER + "A\n")
        self.assertTrue(changed)
        self.assertIn("differs from what Debusine publishes; replacing it", out)

    def test_a_file_this_did_not_write_is_left_alone(self):
        with open(self.path, "w") as f:
            f.write("hand-written\n")
        with self.assertRaises(SystemExit) as e:
            self.write(d.MARKER + "A\n")
        self.assertIn("was not written by this script", str(e.exception))

    def test_a_real_run_runs_the_command(self):
        with mock.patch.object(d.subprocess, "run") as run, mock.patch.object(
            d.os, "geteuid", return_value=0
        ):
            self.write(d.MARKER + "A\n", dry_run=False)
        run.assert_called_once_with(
            ["install", "-m", "644", "/dev/stdin", self.path],
            input=d.MARKER + "A\n",
            text=True,
            check=True,
        )

    def test_sudo_unless_root(self):
        with mock.patch.object(d.os, "geteuid", return_value=1000):
            self.assertEqual(d.as_root(["rm", "x"]), ["sudo", "rm", "x"])
        with mock.patch.object(d.os, "geteuid", return_value=0):
            self.assertEqual(d.as_root(["rm", "x"]), ["rm", "x"])


URL = "https://debusine.debian.net/debian/r-michelin-dbranch/"
RELEASE = "https://deb.debusine.debian.net/debian/r-michelin-dbranch/dists/sid-dbranch/Release"
FINGERPRINT = "F1AFC67A186B22C317920C6C2967DDAFD33F1FF3"


class Main(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.dir)
        sources = os.path.join(self.dir, "sources.list.d")
        prefs = os.path.join(self.dir, "preferences.d")
        os.mkdir(sources)
        os.mkdir(prefs)
        for name, value in (("SOURCES_DIR", sources), ("PREFERENCES_DIR", prefs)):
            p = mock.patch.object(d, name, value)
            p.start()
            self.addCleanup(p.stop)
        p = mock.patch.object(d.os, "geteuid", return_value=1000)
        p.start()
        self.addCleanup(p.stop)

    def main(self, *argv, pages=None):
        pages = dict(pages or {})
        pages.setdefault(RELEASE, "Suite: sid-dbranch\nCodename: sid-dbranch\n")
        out = StringIO()

        def fetch_bytes(url):
            if url not in pages:
                raise urllib.error.HTTPError(url, 404, "Not Found", {}, None)
            body = pages[url]
            return body if isinstance(body, bytes) else body.encode()

        with mock.patch.object(d, "fetch_bytes", side_effect=fetch_bytes), redirect_stdout(out):
            d.main(list(argv))
        return out.getvalue()

    def test_a_dry_run_shows_the_source_the_pin_and_the_update(self):
        url = "https://debusine.debian.net/debian/r-michelin-dbranch/"
        out = self.main("r-michelin-dbranch", "--dry-run", pages={url: page("sid-dbranch")})
        self.assertIn("r-michelin-dbranch: suite sid-dbranch", out)
        self.assertIn("debusine-r-michelin-dbranch.sources\n  with this as its standard input:", out)
        self.assertIn("Pin: release n=sid-dbranch", out)
        self.assertIn("$ sudo apt-get update", out)

    def test_no_pin_leaves_it_out(self):
        url = "https://debusine.debian.net/debian/r-michelin-dbranch/"
        out = self.main(
            "r-michelin-dbranch", "--dry-run", "--no-pin", pages={url: page("sid-dbranch")}
        )
        self.assertNotIn("Pin:", out)

    def test_an_enabled_repository_needs_no_update(self):
        url = "https://debusine.debian.net/debian/r-michelin-dbranch/"
        source, pref = d.paths("r-michelin-dbranch")
        with open(source, "w") as f:
            f.write("# Written by debusine-add-repo.\n" + stanza("sid-dbranch"))
        with open(pref, "w") as f:
            f.write(d.pin("sid-dbranch"))
        out = self.main("r-michelin-dbranch", "--dry-run", pages={url: page("sid-dbranch")})
        self.assertIn("is up to date", out)
        self.assertNotIn("apt-get update", out)

    def test_a_real_run_lists_what_the_suite_offers(self):
        url = "https://debusine.debian.net/debian/r-michelin-dbranch/"
        index = (
            "https://deb.debusine.debian.net/debian/r-michelin-dbranch"
            "/dists/sid-dbranch/main/binary-amd64/Packages"
        )
        source, pref = d.paths("r-michelin-dbranch")
        with open(source, "w") as f:
            f.write("# Written by debusine-add-repo.\n" + stanza("sid-dbranch"))
        with open(pref, "w") as f:
            f.write(d.pin("sid-dbranch"))
        dpkg = mock.Mock(stdout="amd64\n")
        with mock.patch.object(d.subprocess, "run", return_value=dpkg):
            out = self.main(
                "r-michelin-dbranch",
                pages={url: page("sid-dbranch"), index + ".xz": lzma.compress(b"Package: dbranch\n")},
            )
        self.assertIn("sid-dbranch offers (amd64): dbranch", out)

    def test_remove_takes_away_what_is_there(self):
        source, pref = d.paths("r-michelin-dbranch")
        with open(source, "w") as f:
            f.write(d.MARKER)
        out = self.main("r-michelin-dbranch", "--remove", "--dry-run")
        self.assertIn(f"$ sudo rm -f {source}\n", out)
        self.assertIn("$ sudo apt-get update", out)

    def test_remove_when_not_enabled(self):
        out = self.main("r-michelin-dbranch", "--remove", "--dry-run")
        self.assertIn("r-michelin-dbranch is not enabled here", out)

    def test_remove_leaves_files_this_did_not_write(self):
        source, pref = d.paths("r-michelin-dbranch")
        with open(source, "w") as f:
            f.write("hand-written\n")
        out = self.main("r-michelin-dbranch", "--remove", "--dry-run")
        self.assertIn("was not written by this script; leaving it", out)
        self.assertNotIn("rm -f", out)

    def test_the_pin_follows_the_release_codename(self):
        out = self.main(
            "r-michelin-dbranch",
            "--dry-run",
            pages={URL: page("sid-dbranch"), RELEASE: "Suite: sid-dbranch\nCodename: other\n"},
        )
        self.assertIn("Pin: release n=other", out)

    def test_an_unknown_workspace_is_named(self):
        with self.assertRaises(SystemExit) as e:
            self.main("r-michelin-dbrnach", "--dry-run")
        self.assertIn("404 Not Found; is r-michelin-dbrnach the workspace's name?", str(e.exception))

    def test_a_failed_command_is_one_line(self):
        def run(argv, **kw):
            raise subprocess.CalledProcessError(1, argv)

        with mock.patch.object(d.subprocess, "run", side_effect=run), self.assertRaises(
            SystemExit
        ) as e:
            self.main("r-michelin-dbranch", pages={URL: page("sid-dbranch")})
        self.assertIn("failed (exit 1)", str(e.exception))

    @unittest.skipUnless(shutil.which("gpg"), "gpg not installed")
    def test_fingerprint_checks_the_key(self):
        out = self.main(
            "r-michelin-dbranch", "--dry-run", "--fingerprint", FINGERPRINT.lower(),
            pages={URL: page("sid-dbranch")},
        )
        self.assertIn("matches --fingerprint", out)
        with self.assertRaises(SystemExit) as e:
            self.main(
                "r-michelin-dbranch", "--dry-run", "--fingerprint", "0" * 40,
                pages={URL: page("sid-dbranch")},
            )
        self.assertIn("the signing key is not 0000", str(e.exception))

    def test_a_bad_workspace_name_is_refused(self):
        with self.assertRaises(SystemExit), mock.patch("sys.stderr", StringIO()):
            self.main("../etc", "--dry-run")


if __name__ == "__main__":
    unittest.main()
