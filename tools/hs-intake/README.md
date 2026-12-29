# hs-intake

Hyperscale package intake tool. Compares RPM package metadata between
branches to help determine whether a package can be safely rebuilt or
backported.

Shells out to [fedrq](https://src.fedoraproject.org/rpms/fedrq) for
repository queries.

## Installation

```
cargo install hs-intake
```

Requires `fedrq` to be installed and available in `$PATH`.

## Usage

### Comparing packages between branches

```sh
# Compare BuildRequires
hs-intake compare-build-requires systemd c9s f44

# Compare Provides
hs-intake compare-provides systemd c9s f44

# Compare Requires
hs-intake compare-requires systemd c9s f44

# Include unchanged entries
hs-intake compare-requires systemd c9s f44 --show-unchanged

# JSON output
hs-intake compare-provides systemd c9s f44 --json
```

A package that only one of the branches has is compared with nothing on
the other. If neither has it, the command fails.

### Checking if a backport is safe

```sh
# Check if it is safe to backport libbpf from f44 to c9s
hs-intake safe-to-backport libbpf c9s f44

# Also check reverse dependencies on other branches
hs-intake safe-to-backport libbpf c9s f44 --also-check epel9,epel9-next

# JSON output
hs-intake safe-to-backport libbpf c9s f44 --json
```

The `safe-to-backport` command exits with a non-zero status when
concerns are found. Concerns include:

- BuildRequires or Requires that are added or upgraded (may not be
  available on the target branch).
- Provides that are removed or downgraded (may break other packages on
  the target branch).
- Reverse dependencies on the target branch that depend on affected
  Provides.

The report opens with the verdict and the concerns. The differences
follow, each kind under its own heading, such as `Provides removed (in
c9s but not f44):`, and then the reverse dependencies. It is printed
whether or not there are concerns, so to pass it on, for example to
attach it to a task, use the output as it is. When the check cannot be
done, because a query failed or the source branch doesn't have the
package, standard output is empty. A package that only the target branch
lacks is checked as a new package.

`--json` prints the same for a program to read, along with the unchanged
entries. `srpm`, `target_branch` and `source_branch` name what was
checked, and `safe` and `concerns` give the verdict. `build_requires`,
`provides` and `requires` compare the target branch with the source
branch, in that order: in an `upgraded` or `downgraded` entry,
`source_version` is the target branch's version and `target_version` the
source branch's.

## System-wide configuration

This tool keeps no settings of its own, but it does read a `[defaults]`
table — for pinning the flags you always pass — from
`/etc/hs-intake/config.toml` and `~/.config/hs-intake/config.toml`, the
user file overriding the system one per key and command-line flags
overriding both. Either path may be absent. See the root
`DEVELOPMENT.md` for the table format.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
