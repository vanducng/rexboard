# 9. Release and install

**Status:** Accepted, 2026-10-25. Amended 2026-12-27

## Context

rexboard is one binary for macOS on Apple silicon and Linux x86_64. Releases should cost no manual steps, and an install should be checkable and easy to upgrade.

## Decision

- Conventional Commits drive versions through release-please. `fix` is a patch; `feat` and breaking changes are a minor below 1.0. Nobody edits `CHANGELOG.md` or the version by hand.
- Merging the release PR tags the release and creates it as a draft. The same workflow run builds both targets, checks `--version` against the tag, uploads the archives with `SHA256SUMS` to the draft, and only then publishes it.
- Homebrew (`vanducng/tap`) is the main install; its formula is rendered from `SHA256SUMS`, for the latest release only. `install.sh` stays for machines without Homebrew and for older releases, and refuses a checksum mismatch.
- `rexboard upgrade` upgrades the way rexboard was installed and never runs `sudo`. serve restarts itself on the next command ([2](0002-one-serve-daemon-many-clients.md)).

## Consequences

- A merged `feat` or `fix` reaches users without anyone building by hand.
- Commit types matter: a wrong type cuts the wrong version.
- A release whose build fails or is cancelled waits as a draft until someone runs the workflow for its tag. Users stay on the last complete version meanwhile.
- Details are in [Deployment](../deployment.md).

## Supersedes

None. Amended 2026-12-27: a release is a draft until its files are there. It was public from the moment it was tagged, so a macOS build cancelled for want of a machine left v0.37.2 and v0.39.0 with no files to install. `draft` and `force-tag-creation` in release-please's config replace that, and plain `gh` commands replace `softprops/action-gh-release`, which looks a release up by its published tag and publishes it by itself.
