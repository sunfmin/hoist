# 0008: sendoff releases Hoist

## Context

Hoist's release script used to push tags and follow the tap's workflow. As `sendoff help repository` says, “The default publisher is the tap's [release.yml](https://github.com/sunfmin/homebrew-tap/blob/main/.github/workflows/release.yml).” The tap signs macOS. Hoist also needs Linux archives for the instances it starts and a Windows ZIP for Scoop.

## Decision

Release Hoist only when the owner asks. Run `sendoff plan hoist`, review the commits, version and any refusals, then run `sendoff run <plan id>`. Resume an interrupted run with the same id.

sendoff replaces the release steps in `factorium.toml`. It checks the gate, pushes the tag, follows the tap's workflow and verifies the signed archive, formula and local installation.

The gate's `sendoff check` and the tap call `packaging/release.sh build vX.Y.Z OUT` for the universal macOS binary and formula. The build stamps `HOIST_RELEASE` from the tag and leaves `Cargo.toml` alone.

## Consequences

The tag starts `.github/workflows/release.yml` here. It publishes static musl builds for Linux, the Windows ZIP, checksums and the Scoop manifest on Hoist's GitHub release. Instances download Linux from there. The tap checks both Linux archives against `SHA256SUMS` before publishing the formula. If a build fails, inspect the `release vX.Y.Z` run that sendoff tracks.

A manual dispatch checks all five targets at the selected ref using the version in `Cargo.toml`. Its `check release build` run has read access and publishes nothing.

After verifying and installing Hoist, sendoff calls `packaging/release.sh scoop vX.Y.Z` on the release host. It checks the Windows ZIP and manifest against the published checksums and uses `gh` to update the Scoop bucket. If that fails, resuming the same plan retries just the bucket update.
