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
   - The files: `Inverso-<version>-x86_64.AppImage`, `.AppImage.zsync`, `-x86_64.msi`, `-universal.dmg`, the three `inverso-cli-<version>-*` archives, and `SHA256SUMS`.
   - For a release (no suffix): it is marked as "Latest".

A manual run of the workflow ("Run workflow" in the Actions tab) builds all packages but does not publish a release. Use it to test the builds before you tag.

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

Apply these in the GitHub settings of the repository (plan section 7.5).

- [ ] **Branch protection for `main`** (Settings → Branches → Add rule, or Rules → Rulesets):
  - [ ] Require status checks to pass (a fast-forward merge of `develop` passes when CI passed on `develop`): `fmt`, `clippy`, `test (ubuntu-22.04)`, `test (windows-latest)`, `test (macos-latest)`, `licenses`.
- [ ] **Environment `release`** (Settings → Environments → New environment, name `release`):
  - [ ] Deployment branches and tags: "Selected branches and tags", add the tag rule `v*`. Then only tag workflows can use the environment.
  - [ ] No secrets now: the packages are not signed. Signing secrets of a later version go here.
- [ ] **Actions permissions** (Settings → Actions → General → Workflow permissions): "Read repository contents and packages permissions". The publish job asks for `contents: write` itself.
