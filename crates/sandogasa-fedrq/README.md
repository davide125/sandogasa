# sandogasa-fedrq

A Rust wrapper around the [fedrq](https://github.com/gotmax23/fedrq) CLI tool
for querying Fedora and EPEL RPM repositories.

## Features

- Query subpackage provides, requires, and names for a source RPM
- Find reverse dependencies (whatrequires) for a set of packages
- Find source packages that BuildRequire a set of capabilities
- Query BuildRequires for source packages
- Tell in one query whether a name is a source package, and which
  source packages build the binary packages named so, providing it or
  shipping it as a file, with each one's release and Vendor
- For callers' tests, behind the `test-support` feature:
  `Fedrq::with_stand_in`, which runs a script through `sh` with
  fedrq's arguments in place of `fedrq`, so a test can answer for it
  without changing `PATH`

## Usage

```rust
use sandogasa_fedrq::Fedrq;

let fq = Fedrq::for_branch("rawhide");
let provides = fq.subpkgs_provides("systemd")?;

// CentOS Stream 10 with a SIG's published repository read as well (-e)
let sig = Fedrq::for_branch("c10s").with_enabled(vec![
    "@baseurl:https://mirror.stream.centos.org/SIGs/10-stream/hyperscale/$basearch/packages-main/"
        .to_string(),
]);
```

`repo` (`-r`) replaces the branch's repositories with a repository
class; `with_enabled` (`-e`) adds repositories to the branch's own.
Queries are of this machine's architecture: `with_forcearch`
(`--forcearch`) asks about another one's packages, as for a package
built for that one alone. `repolist` is the same for every
architecture, and does not pass it.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.
