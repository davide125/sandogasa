<!-- SPDX-License-Identifier: Apache-2.0 OR MIT -->
<!--
Thanks for contributing. CONTRIBUTING.md explains each item below.
Tick a box once that check has passed on the code you are sending;
leave one unticked only if it cannot hold, and say why on its line.
The "Contribution checks" check fails until the issue is linked and
"Allow edits by maintainers" is checked.
-->

<!-- Fixes #N for a bug, Resolves #N for a feature, Refs #N for part of one -->
Fixes #

## What this changes

<!-- What a user of the tool sees differently, then how. -->

## Tried on

<!-- The command you ran on real data, read-only or with --dry-run, and
its result, or what could not be tested. Leave this section out for
documentation. -->

## Checklist

- [ ] "Allow edits by maintainers" is checked (GitHub does not offer it
      for an organization's fork)
- [ ] `make check` passes
- [ ] `make cov-diff` shows every changed file at 89% or above, or the
      description says why one can't be
- [ ] Tests do not reach the external network
- [ ] `cargo semver-checks --package <crate>` run on each changed crate
      under `crates/`, and the description says what it reported (no
      break, or which break and why it is needed), or that no crate
      under `crates/` changed
- [ ] A `CHANGELOG.md` entry under `## Unreleased`, for anything a user
      would notice
- [ ] `make man` run and the pages committed, if a command line changed
- [ ] Every commit is signed off (`git commit -s`), and carries
      `Assisted-by: AGENT:MODEL` if an AI tool helped write it
