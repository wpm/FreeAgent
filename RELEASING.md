# Releasing

There are two products, each released on its own by publishing a release in the [Releases page](https://github.com/wpm/FreeAgent/releases).

| Product | Tag | A release produces |
|---|---|---|
| Free Agent | `free-agent-v<version>` | `free-agent-types` and `free-agent` on crates.io; desktop installers for macOS, Windows and Linux; signed update bundles and `latest.json` |
| `model-discovery` | `model-discovery-v<version>` | `model-discovery` on crates.io |

The library, the desktop app and the apps in it share a version, which is the tag's. On `main` they all say `0.0.0`, and the workflows stamp the tag's version into them with `.github/scripts/stamp-version.sh`. `model-discovery` has its own version, in its manifest.

## Release Free Agent

If `free-agent` uses something new in `model-discovery`, release that first.

1. **Releases → Draft a new release.**
2. **Choose a tag:** type `free-agent-v<version>`, and choose **Create new tag on publish**. Leave **Target** as `main`.
3. **Previous tag:** choose the last `free-agent-v` tag. GitHub may otherwise pick another product's.
4. Click **Generate release notes**, and title the release `Free Agent <version>`.
5. For a candidate (`-rc.N`), check **Set as a pre-release**. It is built and uploaded, and installed apps are not offered it.
6. Click **Publish release**.

Two workflows run:

- **Release Free Agent** (`release-free-agent.yml`) puts an installation table above the notes, then builds, signs, tries out and uploads the installers.
- **Publish to crates.io** (`publish-crates.yml`) publishes the crates.

When a job fails, open the run and choose **Re-run failed jobs**. It uploads over what is there and skips crates that are already published.

To try the build without a release, run **Release Free Agent** by hand from the Actions tab. A pull request that changes the workflow or its scripts does the same. The installers are then the run's artifacts.

## Release model-discovery

1. In a pull request, set the version in `model-discovery/Cargo.toml` and add it to `model-discovery/CHANGELOG.md`. If `free-agent` needs the new version, raise its requirement in `core/Cargo.toml`.
2. After it is merged, publish a release tagged `model-discovery-v<version>` as above. Uncheck **Set as the latest release**, which is for Free Agent.

## Choosing a version

Each product follows [semver](https://semver.org). Before 1.0, a breaking change bumps the minor version, and anything else the patch.

## Undoing a release

Delete the release and its tag (`git push origin :refs/tags/<tag>`), fix `main`, and publish again with the next patch version. A version on crates.io stays there: `cargo yank` hides it from new dependents.

## Publishing a new crate

crates.io takes a new crate's first version only from a person:

1. `cargo login`, then `cargo publish -p <crate>` from a checkout of `main`.
2. In the crate's **Settings → Trusted Publishing** on crates.io, add a GitHub publisher: owner `wpm`, repository `FreeAgent`, workflow `publish-crates.yml`, environment `release`.
3. Add the crate to `publish-crates.yml`.

## Signing and updates

The macOS app is signed and notarized when the repository has the Apple secrets that `.github/scripts/apple-credentials.sh` names, and is unsigned otherwise. The release notes say which.

Each release carries an update bundle for each platform, signed with the minisign key in the `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` secrets. The build fails without them. The matching public key is `plugins.updater.pubkey` in `gui/tauri.conf.json`. Every installed copy trusts that key for good, so the private key and its password are backed up outside the repository, and the key is never replaced.

An installed app looks for updates at `https://wpm.github.io/FreeAgent/free-agent/latest.json`, which the website copies from the newest full release. Every installed copy keeps the address it was built with, so that address has to go on working.
