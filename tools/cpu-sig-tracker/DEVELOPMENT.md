# cpu-sig-tracker development notes

Design decisions and rules for future work. What the tool does is in
README.md; why it changed is in the workspace CHANGELOG.md.

## "Landed in stock" has one definition

`untag` removes the SIG's build because stock carries the change, and
`retire` closes the tracking issue as landed for the same reason. They
must never disagree: when `untag` judged by Jira alone while `retire`
also read stock's history, PackageKit's c10s update (fixed in stock by
Red Hat's own commit, its RHEL issue closed `Not a Bug`) could be
retired but not untagged, and the only way through was `--force`.

So the answer comes from one place, `landed::landed` (deciding in
`landed::landed_by`), which both call, and `status` too:

1. the SIG's MR merged;
2. the patches the MR adds (`patches`): all in stock, in a build at or
   past the SIG's, is landed; any missing is not, whatever Jira or
   commit messages say, since a commit titled "Fix CVE-X" can fix it
   differently or only in part;
3. only for an MR adding no patches: a commit on stock's branch naming
   the change (its RHEL key, a CVE, the MR's title or branch:
   `ping::evidence_tokens`), then every RHEL issue fixed (see below).

Patches match by upstream commit, then by their change: a cherry-pick
onto another branch gets a new id (PackageKit's SIG patch is
`22656f21`, stock's `ac49526d`, the same change), and Red Hat names its
files its own way. Stock carrying the change differently (adjusted to
older code, or in a rebased tarball with no patch at all) is not
detected yet and is left to the person retiring: comparing against
upstream git history (is the commit in stock's version?) would cover
the rebase case.

`landed::tests::untag_and_retire_agree_on_what_landed` holds
`untag::precondition` to `retire`'s check for landed. New evidence
goes into `landed`, never into one command.

## A Jira resolution is not a fix

An issue closed `Done` can have been closed for inactivity with
nothing fixed: blktrace's RHEL-123605 and RHEL-123606 went from New to
Closed with no fix version, and `retire` once took that as landed.
`jira::verdict_of` reads what a resolution means: fixed only with a fix
version, or as `Done-Errata`; unverified for a `Done` without one;
declined for `Won't Do`, `Not a Bug`, `Obsolete` and the like; a
duplicate judged by what it duplicates. Only fixed counts as landed;
declined and unverified suggest `retire`'s `declined` and `unanswered`
reasons.

## A filing that fails says whether the issue may exist

`jira --file` files with `JiraClient::try_create_issue`, never
`create_issue`, and words a failure with
`sandogasa_rhel_jira::issue::filing_failure`, as `centos-contribute`
does. An issue cannot be taken back, so "not filed" is said only when
it is certain, and after a timeout or a gateway's error the message
gives the search for what the account reported in the last day. The
request is sent once and never retried: a retry could file a second
issue.

## A token goes to Red Hat's Jira only with its account's email

Red Hat's Jira is an Atlassian Cloud site: a token logs in with the
email of the account it belongs to. Paired with another account's email,
the login is refused with 401, which reads as a token that has expired;
sent alone it goes out as a bearer token, a self-hosted Jira's way, and
is answered with 403. `jira::login` therefore takes the rule for an
`atlassian.net` site from `sandogasa_config::jira_login::cloud`, which
`cbspkg` and `centos-contribute` share: `JIRA_TOKEN` counts only beside
`JIRA_EMAIL`, the keyring is asked only for the entry of the email in
use, and the config file's token counts only for the email saved with it
(the `[jira] email` in the same file, where `config` keeps it, or the
shared one when that file has none). A token left unused is warned about
once in a run. Every command gets its client from `jira::client`, so
none reads the variables or the file for a login itself.
