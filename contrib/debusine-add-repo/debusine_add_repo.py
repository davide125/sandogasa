#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Enable a Debusine repository as an apt source, like add-apt-repository.

A Debusine workspace with an archive (a personal repository such as
r-michelin-dbranch) publishes, on its web page, a deb822 apt source
for each of its suites, with the archive's signing key inline. This
fetches that stanza and installs it, so the workspace's packages can
be installed with apt:

    debusine_add_repo.py r-michelin-dbranch

- the source goes to /etc/apt/sources.list.d/debusine-<workspace>.sources;
- an apt pin, /etc/apt/preferences.d/debusine-<workspace>.pref, gives
  the suite priority 100 (as backports have), so its packages are
  installed when asked for or already installed from it, but never
  replace the archive's on their own; --no-pin leaves it out;
- then apt-get update, and the packages the suite offers are listed.

Each command that changes the system is printed before it runs, and
--dry-run only prints them. Run again, it reports a source that
already matches and replaces one it wrote that changed (a rotated
key); a file of the same name it didn't write is left alone. --remove
takes the source and the pin away again.

The key comes from the same Debusine page as the source, so comparing
it with that page proves nothing. Pass --fingerprint with a
fingerprint from somewhere else (the project's README, its
maintainer) to refuse any other key.

Usage: debusine_add_repo.py WORKSPACE [--suite SUITE] [--fingerprint FPR]
       [--scope SCOPE] [--server HOST] [--no-pin] [--dry-run] [--remove]
"""

import argparse
import html.parser
import lzma
import os
import re
import shlex
import shutil
import subprocess
import sys
import urllib.error
import urllib.request

DEFAULT_SERVER = "debusine.debian.net"
DEFAULT_SCOPE = "debian"
SOURCES_DIR = "/etc/apt/sources.list.d"
PREFERENCES_DIR = "/etc/apt/preferences.d"
PIN_PRIORITY = 100
# The first line of every file this writes; a file without it is not
# this script's to replace or remove.
MARKER = "# Written by debusine-add-repo.\n"
# The record type of a fingerprint line in `gpg --with-colons` output.
FINGERPRINT_RECORD = "fpr"


class SuitesParser(html.parser.HTMLParser):
    """Collect the text of each <code> block inside the workspace
    page's <div id="workspace-archive-suites">, one apt source per
    suite."""

    def __init__(self):
        super().__init__()
        self.depth = 0  # nesting inside the suites <div>, 0 when outside
        self.in_code = False
        self.blocks = []

    def handle_starttag(self, tag, attrs):
        if self.depth:
            if tag == "div":
                self.depth += 1
            elif tag == "code":
                self.in_code = True
                self.blocks.append("")
        elif tag == "div" and dict(attrs).get("id") == "workspace-archive-suites":
            self.depth = 1

    def handle_endtag(self, tag):
        if not self.depth:
            return
        if tag == "code":
            self.in_code = False
        elif tag == "div":
            self.depth -= 1

    def handle_data(self, data):
        if self.in_code:
            self.blocks[-1] += data


class Runner:
    """Print each command that changes the system, then run it, unless
    dry_run. A file's content is printed after its command, since the
    command reads it from standard input."""

    def __init__(self, dry_run):
        self.dry_run = dry_run

    def run(self, argv, stdin=None):
        print(f"$ {shlex.join(argv)}")
        if stdin is not None:
            print("  with this as its standard input:")
            for line in stdin.splitlines():
                print(f"    {line}")
        if self.dry_run:
            return
        subprocess.run(argv, input=stdin, text=True, check=True)


def workspace_url(server, scope, workspace):
    """The workspace's web page, where its archive's apt sources are."""
    return f"https://{server}/{scope}/{workspace}/"


def field(stanza, name):
    """A single-line field of a deb822 stanza, or None."""
    m = re.search(rf"^{re.escape(name)}:[ \t]*(\S.*)$", stanza, re.MULTILINE)
    return m.group(1).strip() if m else None


def stanzas(page):
    """The deb822 apt sources on a workspace page, as {suite: stanza}."""
    parser = SuitesParser()
    parser.feed(page)
    found = {}
    for block in parser.blocks:
        text = block.strip("\n") + "\n"
        suite = field(text, "Suites")
        if suite and field(text, "URIs"):
            found[suite] = text
    return found


def pick_suite(found, wanted):
    """The suite to enable: the one asked for, or the only one there
    is. Raises SystemExit with the choices otherwise."""
    if not found:
        sys.exit("the workspace page lists no archive suites; does it have an archive?")
    if wanted:
        if wanted not in found:
            sys.exit(f"no suite {wanted}; the workspace has: {', '.join(sorted(found))}")
        return wanted
    if len(found) > 1:
        sys.exit(f"pick one with --suite: {', '.join(sorted(found))}")
    return next(iter(found))


def signing_key(stanza):
    """The ASCII-armored key inlined in a stanza's Signed-By field, as a
    plain key block (deb822 continuation lines, a lone '.' for a blank
    line), or None."""
    lines = stanza.splitlines()
    for i, line in enumerate(lines):
        if line.startswith("Signed-By:"):
            body = []
            for cont in lines[i + 1:]:
                if not cont.startswith((" ", "\t")):
                    break
                cont = cont[1:]
                body.append("" if cont == "." else cont)
            return "\n".join(body) + "\n" if body else None
    return None


def fingerprints(key):
    """The primary keys' fingerprints gpg reads from an armored key: a
    list, or a string saying why there is none."""
    if not shutil.which("gpg"):
        return "install gpg to see the signing key's fingerprint"
    result = subprocess.run(
        ["gpg", "--show-keys", "--with-colons"],
        input=key,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        return f"gpg could not read the signing key: {result.stderr.strip()}"
    found = []
    primary = False
    for line in result.stdout.splitlines():
        parts = line.split(":")
        if parts[0] == "pub":
            primary = True
        elif parts[0] == "sub":
            primary = False
        elif parts[0] == FINGERPRINT_RECORD and primary:
            found.append(parts[9])
    return found


def normalize_fingerprint(fpr):
    """A fingerprint without spaces, in upper case, so the forms people
    write compare equal."""
    return re.sub(r"\s+", "", fpr).upper()


def pin(codename, priority=PIN_PRIORITY):
    """An apt preferences entry giving everything from the suite
    `priority`, matched on its Release file's Codename (Debusine's carry
    no Origin or Label to match on)."""
    return (
        f"{MARKER}"
        f"Package: *\n"
        f"Pin: release n={codename}\n"
        f"Pin-Priority: {priority}\n"
    )


def paths(workspace):
    """Where the source and the pin for a workspace go."""
    name = f"debusine-{workspace}"
    return (
        os.path.join(SOURCES_DIR, f"{name}.sources"),
        os.path.join(PREFERENCES_DIR, f"{name}.pref"),
    )


def dists_url(stanza, suite):
    """The suite's directory in the archive."""
    return f"{field(stanza, 'URIs').rstrip('/')}/dists/{suite}"


def packages_url(stanza, suite, arch):
    """The suite's Packages index for one architecture; Debusine serves
    it xz-compressed only."""
    return f"{dists_url(stanza, suite)}/main/binary-{arch}/Packages.xz"


def package_names(index):
    """The package names in a Packages index, sorted and without
    repeats."""
    return sorted(set(re.findall(r"^Package:\s*(\S+)", index, re.MULTILINE)))


def as_root(argv):
    """The command, through sudo unless already root."""
    return argv if os.geteuid() == 0 else ["sudo", *argv]


def read(path):
    """A file's text, or None when it is not there."""
    try:
        with open(path) as f:
            return f.read()
    except FileNotFoundError:
        return None


def fetch_bytes(url):
    with urllib.request.urlopen(url, timeout=30) as r:
        return r.read()


def fetch(url):
    return fetch_bytes(url).decode()


def ours(text):
    """Whether a file's text is one this script wrote."""
    return text is not None and text.startswith(MARKER)


def write(runner, path, text):
    """Install `text` at `path` unless it is there already; whether
    anything changed. A file this script didn't write is left alone."""
    current = read(path)
    if current == text:
        print(f"{path} is up to date")
        return False
    if current is not None:
        if not ours(current):
            sys.exit(f"{path} exists and was not written by this script; move it away first")
        print(f"{path} differs from what Debusine publishes; replacing it")
    runner.run(as_root(["install", "-m", "644", "/dev/stdin", path]), stdin=text)
    return True


def codename(stanza, suite):
    """The suite's Codename from its Release file, which the pin matches
    on; the suite's name when the Release file can't be read."""
    try:
        release = fetch(f"{dists_url(stanza, suite)}/Release")
    except (OSError, UnicodeDecodeError) as e:
        print(f"could not read the suite's Release file ({e}); pinning on {suite}")
        return suite
    return field(release, "Codename") or suite


def list_packages(stanza, suite):
    """Print the packages the suite offers for this machine's
    architecture; a failure is a note, since everything else is done."""
    try:
        arch = subprocess.run(
            ["dpkg", "--print-architecture"], capture_output=True, text=True, check=True
        ).stdout.strip()
        index = lzma.decompress(fetch_bytes(packages_url(stanza, suite, arch))).decode()
    except (OSError, subprocess.CalledProcessError, lzma.LZMAError, UnicodeDecodeError) as e:
        print(f"could not list the suite's packages: {e}", file=sys.stderr)
        return
    names = package_names(index)
    print(f"{suite} offers ({arch}): {', '.join(names) or 'nothing yet'}")


def enable(args, runner):
    url = workspace_url(args.server, args.scope, args.workspace)
    try:
        page = fetch(url)
    except urllib.error.HTTPError as e:
        sys.exit(f"{url}: {e.code} {e.reason}; is {args.workspace} the workspace's name?")
    except (OSError, UnicodeDecodeError) as e:
        sys.exit(f"could not read {url}: {e}")
    found = stanzas(page)
    suite = pick_suite(found, args.suite)
    stanza = found[suite]
    print(f"{args.workspace}: suite {suite}, from {field(stanza, 'URIs')}")
    key = signing_key(stanza)
    keys = fingerprints(key) if key else []
    if isinstance(keys, str):
        print(f"  ({keys})")
        keys = []
    for fingerprint in keys:
        print(f"  signing key {fingerprint}")
    if args.fingerprint:
        wanted = normalize_fingerprint(args.fingerprint)
        if wanted not in keys:
            sys.exit(
                f"the signing key is not {wanted}; nothing was changed"
                if keys
                else f"could not check the signing key against {wanted}; nothing was changed"
            )
        print("  matches --fingerprint")
    source, pref = paths(args.workspace)
    changed = write(runner, source, MARKER + stanza)
    if args.no_pin:
        current = read(pref)
        if ours(current):
            runner.run(as_root(["rm", "-f", pref]))
            changed = True
    else:
        changed = write(runner, pref, pin(codename(stanza, suite))) or changed
    if changed:
        runner.run(as_root(["apt-get", "update"]))
    if not args.dry_run:
        list_packages(stanza, suite)


def remove(args, runner):
    gone = []
    for path in paths(args.workspace):
        current = read(path)
        if current is None:
            continue
        if ours(current):
            gone.append(path)
        else:
            print(f"{path} was not written by this script; leaving it")
    if not gone:
        print(f"{args.workspace} is not enabled here by this script")
        return
    runner.run(as_root(["rm", "-f", *gone]))
    runner.run(as_root(["apt-get", "update"]))


def main(argv=None):
    ap = argparse.ArgumentParser(
        description="Enable a Debusine repository as an apt source.",
    )
    ap.add_argument("workspace", help="the workspace, such as r-michelin-dbranch")
    ap.add_argument("--dry-run", action="store_true", help="print the commands only")
    ap.add_argument(
        "--fingerprint",
        metavar="FPR",
        help="refuse a signing key with any other fingerprint",
    )
    ap.add_argument("--no-pin", action="store_true", help="leave out the priority-100 pin")
    ap.add_argument("--remove", action="store_true", help="remove the source and the pin")
    ap.add_argument("--scope", default=DEFAULT_SCOPE, help=f"default: {DEFAULT_SCOPE}")
    ap.add_argument("--server", default=DEFAULT_SERVER, help=f"default: {DEFAULT_SERVER}")
    ap.add_argument("--suite", help="the suite, when the archive has several")
    args = ap.parse_args(argv)
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", args.workspace):
        ap.error(f"not a workspace name: {args.workspace}")
    runner = Runner(args.dry_run)
    try:
        if args.remove:
            remove(args, runner)
        else:
            enable(args, runner)
    except subprocess.CalledProcessError as e:
        sys.exit(f"{shlex.join(e.cmd)} failed (exit {e.returncode})")


if __name__ == "__main__":
    main()
