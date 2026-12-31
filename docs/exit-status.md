# Exit statuses

What the exit status of a sandogasa tool says, for a script or another
program that runs it.

## Checks

A command that checks something, and whose exit status reports what it
found, exits with one of these:

| Status | Meaning |
| --- | --- |
| 0 | Checked, and nothing found |
| 1 | Checked, with findings; the report is on standard output |
| 2 | No result: a query failed, what was asked about doesn't exist, or the command line was wrong |

With 2, nothing is printed on standard output, only the error on standard
error. So whatever is on standard output is a whole report, to be passed
on as it is.

These commands follow it:

| Tool | Command | A finding is |
| --- | --- | --- |
| `hs-intake` | `safe-to-backport` | a concern about the backport |
| `hs-relmon` | `dupe-subpkgs` | a binary package shipped by two sources |
| `hs-relmon` | `file-conflicts` | a file shipped by two sources |

`dupe-subpkgs --fix` at a terminal is no check: it asks which build to
untag, and exits with 0 once it has asked about every collision, whatever
was answered, or with 1 when a build could not be untagged.

`hs-intake`'s `compare-build-requires`, `compare-provides` and
`compare-requires` exit with 0 whether or not there are differences, and
with 2 when there is no result.

The other tools' checks don't all tell a finding from an error yet
([#493](https://github.com/michel-slm/sandogasa/issues/493)): there, 1
can be either.

## Everything else

Any other command exits with 0 when it worked, 2 when the command line was
wrong, and otherwise with 1. `dbranch` exits with the status of the
program that failed, when that is why it stopped.
