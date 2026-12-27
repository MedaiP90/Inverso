# Releasing Inverso

A tag `v<version>` starts `.github/workflows/release.yml`. The workflow builds the packages for Linux, Windows, and macOS and publishes a GitHub release. You do not upload files by hand.

## Versions

Inverso uses [Semantic Versioning](https://semver.org/). Only these forms are valid:

| Version | Example | GitHub release |
|---|---|---|
| `X.Y.Z` | `1.2.0` | Release, marked as "latest" |
| `X.Y.Z-alpha.N` | `1.2.0-alpha.1` | Pre-release |
| `X.Y.Z-beta.N` | `1.2.0-beta.2` | Pre-release |
| `X.Y.Z-rc.N` | `1.2.0-rc.1` | Pre-release |

`N` is 1 to 99 (the MSI version needs this). A pre-release never replaces the "latest" release. The workflow stops if the version has a different form.

## Steps

1. **Update `CHANGELOG.md`.** Rename `## [Unreleased]` to `## [<version>] - <YYYY-MM-DD>` and add a new empty `## [Unreleased]` above it. Update the link references at the end of the file. The text of this section becomes the release notes, so write it for users. Check it:

   ```sh
   python3 scripts/changelog_section.py CHANGELOG.md <version>
   ```

2. **Bump the version** in `[workspace.package]` of the root `Cargo.toml`. Then run `cargo check --workspace` to update `Cargo.lock`.
3. **Commit** on `develop`, merge into `main`, and wait until CI passes on `main`:

   ```sh
   git commit -am "chore(release): <version>"
   ```

4. **Tag and push** the merge commit on `main`:

   ```sh
   git tag v<version>
   git push origin v<version>
   ```

5. **Check the release.** Open the "Release" workflow run in the Actions tab. When it is done, open the release and check:
   - The title and the tag are `v<version>`, and "Pre-release" is set only for a version with a suffix.
   - The notes have the changelog section, the pre-release warning (pre-releases only), the install notes for Windows and macOS, and the `SHA256SUMS` content.
   - The files: `Inverso-<version>-x86_64.AppImage`, `.AppImage.zsync`, `-x86_64.msi`, `-arm64.dmg`, the three `inverso-cli-<version>-*` archives, and `SHA256SUMS`.
   - For a release (no suffix): it is marked as "Latest".

A manual run of the workflow ("Run workflow" in the Actions tab) builds all packages but does not publish a release. Use it to test the builds before you tag.

## Third-party notices

`THIRD-PARTY-NOTICES.txt` lists the licenses of all crates, the film data, and the fonts in the binaries. The app shows it in Settings → About and every package contains it. Every package also contains `LICENSE` and `SPEKTRAFILM_LICENSE.txt`, the license of the film data. After a change of `Cargo.lock`, make it again and commit it:

```sh
cargo install cargo-about --version 0.9.3 --locked --features cli   # one time
scripts/third_party_notices.sh
```

The `licenses` CI job fails if the committed file is not up to date.

## What the workflow checks

The first job stops the release before the long builds if:

- the tag is not the same as the version in `Cargo.toml`,
- the version is not one of the forms above,
- `CHANGELOG.md` has no section for the version, or the section is empty.

## If a release fails

- **The workflow failed before the publish job:** nothing is published. Fix the problem, then move the tag to the new commit:

  ```sh
  git tag -d v<version>
  git push --delete origin v<version>
  git tag v<version>
  git push origin v<version>
  ```

- **The release is published but wrong:** do not move the tag, because users can have the files. Release a new version (for example the next `-rc.N` or the next patch).

## Repository settings (one time)

These settings are applied in the GitHub settings of the repository (plan section 7.5). Status: all applied on 2026-12-19. Use this list to check them or to set them again, for example on a fork.

- [x] **Actions permissions** (Settings → Actions → General → Workflow permissions): "Read repository contents and packages permissions". "Allow GitHub Actions to create and approve pull requests" is off. The publish job asks for `contents: write` itself.
- [x] **Environment `release`** (Settings → Environments):
  - [x] Deployment branches and tags: "Selected branches and tags", with the tag rule `v*`. Only tag workflows can use the environment.
  - [x] No secrets and no required reviewers: the packages are not signed. Signing secrets of a later version go here.
- [x] **Ruleset `main`** (Settings → Rules → Rulesets), active, target: the default branch:
  - [x] Restrict deletions and block force pushes.
  - [x] Require status checks to pass: `fmt`, `clippy`, `test (ubuntu-22.04)`, `test (windows-latest)`, `test (macos-latest)`, `licenses`. A fast-forward merge of `develop` passes when CI passed on `develop`, because the commit is the same.
  - Not required: a pull request before merging, and `dataset-metrics` (it runs only after a push to `main`, so it would always block).

If a check is renamed in `.github/workflows/ci.yml`, update the ruleset too. If you do not, `main` waits for a check that never runs.
