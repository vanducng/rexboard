# Deployment

`rexboard` ships as GitHub release archives. Nothing runs on a server.

## CI

`.github/workflows/ci.yml` runs on every pull request and on pushes to `main`:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Releases

Conventional commits drive releases.

1. Commits land on `main`. release-please (`.release-please-config.json`, `.release-please-manifest.json`) keeps a release PR open with the next version and its `CHANGELOG.md` entry.
2. `fix` bumps the patch. `feat` and breaking changes bump the minor while the version is below 1.0. `docs`, `refactor`, `chore`, `test`, and `ci` alone cut no release.
3. Merging the release PR updates `Cargo.toml` and `Cargo.lock`, tags `vX.Y.Z`, and creates the GitHub release as a draft, with release-please's notes. `draft` and `force-tag-creation` in `.release-please-config.json` do this: the tag has to exist at once, for the build to check it out and for release-please to find the last release.
4. The same `release` workflow run builds `aarch64-apple-darwin` and `x86_64-unknown-linux-gnu` with `cargo build --release --locked`, checks that `rexboard --version` matches the tag, and packs `rexboard`, `README.md`, and `LICENSE` into `rexboard-vX.Y.Z-TARGET.tar.gz`. The `publish` job uploads both archives and `SHA256SUMS` to the draft, then publishes it. Until then `releases/latest`, `install.sh` and `rexboard upgrade` stay on the last complete version. A version that finishes after a higher one is public does not become the latest.
5. The `homebrew` job renders `Formula/rexboard.rb` from that release's `SHA256SUMS` with `scripts/homebrew-formula.sh` and commits it to [vanducng/homebrew-tap](https://github.com/vanducng/homebrew-tap) with the `HOMEBREW_TAP_GITHUB_TOKEN` secret. Without the secret it skips with a notice. It runs only after `publish` succeeds, or on its own with `homebrew_only` (see below), which cannot read a draft. It moves the tap only when the tag is the one `releases/latest` names, so finishing an older version leaves the tap alone, with a notice. A formula that is already at the tag commits nothing.

After a release goes public, `releases/latest` should name it. If it does not, `gh release edit vX.Y.Z --repo vanducng/rexboard --latest` puts it right; then run the workflow with `homebrew_only` (see below), since the tap was not moved. A release marked as a pre-release never becomes the latest, and `gh release edit vX.Y.Z --prerelease=false` clears it.

Do not edit `CHANGELOG.md` or the version by hand. To force a version, push an empty commit to `main` with a `Release-As: X.Y.Z` footer.

The build and release-please share one workflow run because a tag created with `GITHUB_TOKEN` starts no new run. A `v*` tag pushed by hand starts its own run; with no release for the tag yet, `publish` creates one with GitHub's generated notes.

## When a build does not finish

If either build fails or is cancelled, the `release` run ends as failed and `publish` and `homebrew` are skipped. A macOS build that found no machine is cancelled after about 15 minutes, with the annotation `The job was not acquired by Runner of type hosted even after multiple attempts` and a notice about macOS arm64 capacity.

The release stays a draft, which only people with push access see, so installs and upgrades keep getting the last complete version. (A tag pushed by hand has no release at all yet.) Finish it with:

```bash
gh workflow run release --repo vanducng/rexboard -f tag=vX.Y.Z
```

That builds the tag again, uploads the files, publishes the release and writes the formula. Do not publish the draft on the GitHub page: it would be public without its files. On the release PR's own run, "Re-run failed jobs" also finishes it, but "Re-run all jobs" ends green and does nothing.

If the machine does not come again, run it again. While the release is a draft, a failed run changes nothing users see, and the next one replaces any files it left. Runs started from `main` take turns, so a second one waits for the first. Once one has published the release, cancel any still waiting: it would replace the public files with new sha256 sums.

## Rebuild assets

Run the `release` workflow by hand with an existing tag, like `v0.1.0`, to rebuild that tag's archives and upload them again; for the latest release it republishes the Homebrew formula too. A release that is already public stays public while its files are replaced:

```bash
gh workflow run release --repo vanducng/rexboard -f tag=v0.1.0
```

That gives the archives new sha256 sums, so do not run it on a release people already installed. To publish only the Homebrew formula from the latest release's existing archives and `SHA256SUMS`, add `homebrew_only`. It skips release-please and the build, and leaves the release untouched:

```bash
gh workflow run release --repo vanducng/rexboard -f tag=vX.Y.Z -f homebrew_only=true
```

## Install or upgrade

With Homebrew (macOS on Apple silicon, Linux x86_64):

```bash
brew install vanducng/tap/rexboard
brew upgrade rexboard
```

[`rexboard upgrade`](cli.md#rexboard-upgrade) does the same for either install method. However you upgrade, the next command replaces the older serve, once, so nothing needs stopping by hand ([`rexboard serve`](cli.md#rexboard-serve)).

Without Homebrew, or for a release other than the latest (the tap keeps only the latest), use `install.sh` at the repo root. To switch from it to Homebrew, remove `~/.local/bin/rexboard` first, so the two do not shadow each other:

```bash
curl -fsSL https://raw.githubusercontent.com/vanducng/rexboard/main/install.sh | sh
```

It picks the release target for the machine, downloads that archive and `SHA256SUMS`, refuses a checksum mismatch, and replaces the binary in one `mv`. It does nothing when that version is already installed. `REXBOARD_INSTALL_DIR` changes the directory (default `~/.local/bin`). `REXBOARD_VERSION=vX.Y.Z` installs a given release.

## Roll back

Install the previous release by its tag:

```bash
curl -fsSL https://raw.githubusercontent.com/vanducng/rexboard/main/install.sh | REXBOARD_VERSION=v0.1.0 sh
```

To pull a bad release, mark it as a pre-release or delete it in GitHub, then ship the fix as a new `fix` commit so release-please cuts the next patch.
