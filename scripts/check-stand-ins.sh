#!/bin/bash
# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# Fail when Rust code sets an executable mode written as a literal. A
# test that writes a stand-in for an external CLI and makes it
# executable itself can fail at random with "Text file busy": another
# test thread forking meanwhile holds the file open for writing until
# its child execs (#316, a Koji %check failure on ppc64le). Tests make
# such files with sandogasa_config::test_support::install_stand_in,
# which writes them from a child process instead; a script that is
# only read by `sh` needs no mode at all.
#
# Code that sets such a mode for the user (a config directory, a test
# script a tool generates) carries a `check-stand-ins: allow` comment,
# with the reason, on the line of the call or the line above it.
set -euo pipefail
cd "$(dirname "$0")/.."

# A mode-setting call (from_mode, set_mode, OpenOptions' or
# DirBuilder's .mode) with an octal literal that has an execute bit
# anywhere in its arguments (`perms.mode() | 0o111`), the call possibly
# split over lines.
hits=$(find crates tools -name '*.rs' -print0 |
  xargs -0 perl -0777 -ne '
    my @lines = split /\n/, $_, -1;
    while (/(?:from_mode|set_mode|\.mode)\((?:[^;()]|\([^;()]*\))*?\b0o[0-7]*[1357][0-7]{0,2}\b/g) {
      my $line = 1 + (substr($_, 0, $-[0]) =~ tr/\n//);
      next if grep { defined && /check-stand-ins: allow/ }
        @lines[$line - 1, $line >= 2 ? $line - 2 : $line - 1];
      print "$ARGV:$line\n";
    }')

if [ -n "$hits" ]; then
  echo "$hits"
  echo "error: make a test's executable stand-in with sandogasa_config::test_support::install_stand_in (see DEVELOPMENT.md); mark a mode set for the user with a 'check-stand-ins: allow' comment" >&2
  exit 1
fi
