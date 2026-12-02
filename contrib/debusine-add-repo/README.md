# debusine-add-repo

Enable a [Debusine](https://debusine.debian.net/) personal repository
as an apt source, the way `add-apt-repository` enables a PPA:

```sh
contrib/debusine-add-repo/debusine_add_repo.py r-michelin-dbranch
```

A Debusine workspace with an archive publishes, on its web page, a
deb822 apt source for each of its suites, with the archive's signing
key inline. The script reads that stanza and:

- writes it to `/etc/apt/sources.list.d/debusine-<workspace>.sources`;
- writes an apt pin, `/etc/apt/preferences.d/debusine-<workspace>.pref`,
  giving the suite priority 100, as backports have: its packages are
  installed when asked for, and upgraded from it once installed, but
  never replace the archive's on their own (`--no-pin` leaves it out);
- runs `apt-get update` and lists the packages the suite offers for
  this machine's architecture.

It prints the signing key's fingerprint, with `gpg` installed. That key
comes from the same page as the source, so comparing the two proves
nothing; `--fingerprint` takes one from somewhere else, such as the
project's README, and refuses any other key before changing anything.

Each command that changes the system is printed before it runs,
through `sudo` unless run as root, followed by the file content it
reads from standard input; `--dry-run` only prints them. Run again, it
leaves a matching source alone and replaces one it wrote that changed,
such as after a key rotation; it stops rather than replace a file of
the same name it didn't write. `--remove` takes the source and the pin
away, again leaving alone any file it didn't write. The pin matches the
suite's `Codename`, read from its `Release` file.

| Option | What it does |
| --- | --- |
| `--dry-run` | Print the commands without running them |
| `--fingerprint FPR` | Refuse a signing key with any other fingerprint |
| `--no-pin` | Leave out the priority-100 pin |
| `--remove` | Remove the source and the pin |
| `--scope SCOPE` | The Debusine scope (default `debian`) |
| `--server HOST` | The Debusine server (default `debusine.debian.net`) |
| `--suite SUITE` | The suite, when the archive has several |

It needs Python 3 and nothing beyond its standard library, so it runs
without the `debusine` client.

Its tests: `make contrib-test`.
