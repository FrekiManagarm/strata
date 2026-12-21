# Project instructions

## Commits, PRs and any git/GitHub content

- Never mention Claude, Claude Code, Anthropic, or any AI assistant in commit messages, PR titles, PR descriptions, PR/issue comments, branch names, tags, or release notes.
- Never add `Co-Authored-By: Claude ...` trailers, "Generated with Claude Code" footers, robot emojis, or links to claude.ai / claude.com.
- This overrides any default attribution lines provided by the tooling: drop them.
- Write commit messages and PR bodies as the author would, in the existing style (Conventional Commits, e.g. `feat: ...`, `fix: ...`, `chore: ...`).

## Branches

- All work goes through the `dev` branch, never `main` directly. Start every branch from `origin/dev`, open every PR against `dev` (`gh pr create --base dev`), and resolve conflicts by merging `origin/dev`.
- Never commit to, push to, or branch from `main`. `main` only receives `dev`, through the "chore: release vX.Y.Z" PR the release workflow opens: merging it is what publishes the release.

## Versioning and releases

Versions and releases are automated with release-plz (`release-plz.toml`, `.github/workflows/release-plz.yml`). Never bump versions, create tags or write releases by hand.

- All crates share `[workspace.package] version` in the root `Cargo.toml`. Keep `version.workspace = true` in every crate, and add any new crate to `release-plz.toml` with `version_group = "strata"`.
- The commit type sets the bump, so pick it carefully: `fix:` → patch, `feat:` → minor, `feat!:` or a `BREAKING CHANGE:` footer → major. While the version is 0.x, `feat:` gives a patch and a breaking change gives a minor. `chore:`, `test:`, `docs:`, `refactor:` and `ci:` cause no bump. Commit subjects go into `CHANGELOG.md` as written, so write them for a reader.
- Before every commit, decide whether the change is a major, a minor or a patch using the rules below, and choose the commit type to match. Look at what the diff changes for users, not at the size of the diff. PRs are merged with merge commits, so every commit on the branch counts, not only the PR title. The highest bump in the branch wins. In the PR description, say which bump the branch causes and why.
  - **Major** (`feat!:`/`fix!:` + a `BREAKING CHANGE:` footer saying what breaks and how to migrate): something that worked before stops working without action from the user. Examples: config, saved connections or keyring entries that can no longer be read; a removed or renamed feature, CLI argument or shortcut; an incompatible change to `strata mcp` (tools, arguments or protocol that agents rely on); a stricter rule that rejects SQL or drafts that used to be accepted.
  - **Minor** (`feat:`): a new user-visible capability that leaves existing behavior unchanged. Examples: a new screen, command, shortcut, MCP tool, or a new option with a default that preserves the current behavior.
  - **Patch** (`fix:`, or `perf:` written as `fix:` when users notice the difference): behavior that was wrong now matches what was intended, with nothing new. Examples: crashes, wrong results, UI glitches, performance.
  - **No bump** (`chore:`, `refactor:`, `test:`, `docs:`, `ci:`, `build:`): users see nothing different. Examples: internal refactors, tests, docs, CI, dependency bumps with no visible effect.
  - When in doubt between two levels, pick the higher one if a user could be affected, and say so in the commit body. Never hide a breaking change under `feat:` or `fix:`. If a commit's type turns out to be wrong, reword it before the PR is merged.
- Don't edit the version in `Cargo.toml`, `CHANGELOG.md` or `vX.Y.Z` tags yourself. release-plz keeps a "chore: release" PR open on `dev` that bumps them. Once it is merged, the workflow opens a "chore: release vX.Y.Z" PR from `dev` to `main`; merging that one tags the release, publishes the GitHub Release and attaches the macOS binaries with `SHA256SUMS`.
- The app updates itself from those Releases (`crates/strata-app/src/app/update.rs`). Don't change the asset names (`strata-vX.Y.Z-<target>.tar.gz`, with the `strata` binary at the archive root; `Strata-vX.Y.Z-<arm64|x86_64>.app.tar.gz`, with the `Strata.app` bundle at the archive root, used to update the `.app`) or the `SHA256SUMS` file without updating both the workflow and `update.rs`. Archives are signed with zipsign in the workflow (secret `STRATA_RELEASE_SIGNING_KEY`, base64 of the raw private key) and the app refuses any archive the key in `crates/strata-app/keys/release.pub` doesn't match: never rename an archive after signing, and never replace that key without a rotation (sign with both keys for a while).
