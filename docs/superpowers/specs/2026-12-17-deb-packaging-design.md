# Debian (`.deb`) Packaging in GitHub Actions — Design

## Intent & Why

Distribute `ipsync` as installable Debian/Ubuntu `.deb` packages (compatible with `apt` / `dpkg`) for `x64` and `arm64`, built automatically alongside the existing release binaries in `.github/workflows/build.yml`.

## Goals, Non-Goals, Anti-Goals

- **Goals:**
  - Produce two `.deb` packages per build: `ipsync-x64-{version}.deb` (Debian arch `amd64`) and `ipsync-arm64-{version}.deb` (Debian arch `arm64`).
  - Install `/usr/local/bin/ipsync` (`0755`, `root:root`).
  - Install a sample `/etc/ipsync/config.yaml` (`0600`, `root:root`), registered in `DEBIAN/conffiles` so upgrades never overwrite user edits.
  - Install `/lib/systemd/system/ipsync.service` (`0644`, `root:root`) with `Type=notify`, without enabling or starting the service on install.
  - Upload `.deb` files as workflow artifacts on all runs and as GitHub Release assets on `v*` tag / release runs.
- **Non-Goals:**
  - Hosting an APT repository (`Packages.gz`, GPG signing, GitHub Pages repo).
  - Building `.rpm` or `.apk` packages.
  - Enabling or starting `ipsync.service` automatically during installation.
- **Anti-Goals:**
  - Overwriting an existing `/etc/ipsync/config.yaml` on package upgrade.
  - Failing installation in container/chroot environments where `systemd` is not running.
  - Committing personal domains, IPs, or API keys in the sample config (use `example.com` placeholders only).

## Constraints

- Repo `.gitignore` ignores `*.yaml`, so the checked-in sample config template should be named `packaging/deb/config.yaml.example` (copied into the package as `/etc/ipsync/config.yaml`).
- Static `musl` binaries (`ipsync-linux-x64`, `ipsync-linux-arm64`) are already built in `build-binaries`; `.deb` packages have no runtime shared-library dependencies (`Depends:` empty or minimal).
- Version resolution: strip leading `v` from the git tag on tag/release triggers (`v0.0.1` → `0.0.1`); fall back to `Cargo.toml` version on non-tag runs (PR / push to `main`) so packaging is always tested in CI.

## Approaches Considered

1. **Direct `dpkg-deb` with static packaging assets *(Selected)*** — Keep `packaging/deb/` assets (`config.yaml.example`, `ipsync.service`, maintainer scripts, `build-deb.sh`) in the repo and run a dedicated `build-deb` job on `ubuntu-latest` after `build-binaries`.
   - *Tradeoffs:* Zero external CI tool installs (`dpkg-deb` is preinstalled), ~5s runtime, exact control over paths, permissions, `conffiles`, and filenames; maintains a small (~60-line) shell script.
2. **`cargo-deb` via `Cargo.toml` metadata** — Configure `[package.metadata.deb]` in `Cargo.toml` and run `cargo deb --no-build`.
   - *Tradeoffs:* Keeps metadata in `Cargo.toml`, but requires installing `cargo-deb` in CI and overriding defaults for `/usr/local/bin` and cross-compiled `musl` binaries.
3. **`nfpm` (declarative YAML packager)** — Define `packaging/nfpm.yaml` and run `nfpm package` in CI.
   - *Tradeoffs:* Declarative and easily extended to `.rpm`/`.apk`, but adds a third-party CI tool when only `.deb` is needed.

**Why #1 was picked:** Simplest setup, no third-party CI dependencies, and full control over the exact layout and permissions requested.

## Decisions Made

- **Filename & architecture mapping:** `ipsync-x64-{version}.deb` (`Architecture: amd64`) and `ipsync-arm64-{version}.deb` (`Architecture: arm64`).
- **Version source:** Git release tag (`v0.0.1` → `0.0.1`), with `Cargo.toml` fallback on non-tag CI runs.
- **Installed files & permissions:**
  - `/usr/local/bin/ipsync` — `0755` (`root:root`)
  - `/etc/ipsync/config.yaml` — `0600` (`root:root`), `/etc/ipsync` directory `0750` or `0755` (`root:root`), listed in `DEBIAN/conffiles`
  - `/lib/systemd/system/ipsync.service` — `0644` (`root:root`)
- **Systemd behavior (builder's proposal):**
  - `ipsync.service` matches `README.md` (`Type=notify`, `ExecStart=/usr/local/bin/ipsync --config /etc/ipsync/config.yaml`, `Restart=on-failure`, `RestartSec=10`).
  - `postinst` runs `systemctl daemon-reload` (only if `/run/systemd/system` exists) and prints a short note reminding the user to edit `/etc/ipsync/config.yaml` and run `systemctl enable --now ipsync`. Does **not** enable or start the unit.
  - `prerm` stops and disables the service on package removal (`remove`) if systemd is running; `postrm` runs `systemctl daemon-reload`.

## Left to the Builder

- Exact `DEBIAN/control` metadata fields (`Section: net`, `Priority: optional`, `Maintainer`, `Homepage`, `Description`, `Installed-Size`).
- `build-deb.sh` argument handling and CI verification step (`dpkg-deb --info` and `dpkg-deb --contents` assertions for paths and file modes).
- Exact `actions/download-artifact` / `upload-artifact` / `softprops/action-gh-release` wiring in `.github/workflows/build.yml`.
