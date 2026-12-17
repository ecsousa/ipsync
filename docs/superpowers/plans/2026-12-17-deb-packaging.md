# Debian (`.deb`) Packaging Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add Debian `.deb` package building for `x64` (`amd64`) and `arm64` (`arm64`) to `.github/workflows/build.yml`, producing `ipsync-x64-{version}.deb` and `ipsync-arm64-{version}.deb` from the Linux `musl` release binaries.

**Architecture:** Store static Debian packaging assets (sample config template, `systemd` unit, and POSIX `sh` maintainer scripts) alongside a `dpkg-deb` assembly script in `packaging/deb/`. A dedicated `build-deb` job in `.github/workflows/build.yml` consumes the Linux `musl` binary artifacts from `build-binaries`, resolves `{version}` from the git release tag (falling back to `Cargo.toml` on non-tag runs), builds and verifies both `.deb` packages, and uploads them as workflow artifacts and GitHub Release assets.

**Tech Stack:** Bash, POSIX `sh`, `dpkg-deb` (`ubuntu-latest`), GitHub Actions YAML.

**Spec:** [docs/superpowers/specs/2026-12-17-deb-packaging-design.md](../specs/2026-12-17-deb-packaging-design.md)

## Global Constraints

- Output filenames: `ipsync-x64-{version}.deb` (`Architecture: amd64`) and `ipsync-arm64-{version}.deb` (`Architecture: arm64`).
- Installed binary: `/usr/local/bin/ipsync` with mode `0755` (`root:root`).
- Installed sample config: `/etc/ipsync/config.yaml` with mode `0600` (`root:root`), listed in `DEBIAN/conffiles`.
- Repo `.gitignore` ignores `*.yaml`; checked-in template must be `packaging/deb/config.yaml.example` using `example.com` placeholders only (no personal domains/keys).
- Installed systemd unit: `/lib/systemd/system/ipsync.service` with mode `0644` (`root:root`), `Type=notify`, `ExecStart=/usr/local/bin/ipsync --config /etc/ipsync/config.yaml`; **never** enabled or started on install.
- Version comes from git release tag (`v0.0.1` → `0.0.1`), falling back to `Cargo.toml` on branch/PR runs.

## Review Focus

1. **Invalid `<arch>` argument (e.g., `marm64` or `amd64`)** — `build-deb.sh` must exit non-zero with a clear error rather than emitting a broken `DEBIAN/control`. (Pinned in Task 2)
2. **Invalid or `v`-prefixed version (e.g., `v0.0.1` or empty)** — Debian `Version:` must start with a digit; `build-deb.sh` must reject non-digit-prefixed versions, and CI must strip leading `v`. (Pinned in Task 2 & Task 3)
3. **Container / non-systemd installs** — `postinst`, `prerm`, and `postrm` must guard `systemctl` calls with `[ -d /run/systemd/system ]` and never fail if systemd is absent. (Pinned in Task 1)
4. **Upgrade vs. remove lifecycle** — `/etc/ipsync/config.yaml` must be in `DEBIAN/conffiles`, and `prerm` must only stop/disable `ipsync.service` on `remove` (not `upgrade`). (Pinned in Task 1 & Task 2)
5. **All GitHub Actions triggers (`release`, `refs/tags/v*`, `push` to `main`, `pull_request`)** — CI version resolution must produce a valid semver string on every trigger without failing on untagged runs. (Pinned in Task 3)

---

### Task 1: Static Debian Packaging Assets & Maintainer Scripts

**Files:**
- Create: `packaging/deb/config.yaml.example`
- Create: `packaging/deb/ipsync.service`
- Create: `packaging/deb/postinst`
- Create: `packaging/deb/prerm`
- Create: `packaging/deb/postrm`

**Interfaces:**
- Consumes: `README.md` sample config and systemd unit specification.
- Produces: Static files read by `packaging/deb/build-deb.sh` (Task 2):
  - `packaging/deb/config.yaml.example` → copied to `/etc/ipsync/config.yaml` (`0600`)
  - `packaging/deb/ipsync.service` → copied to `/lib/systemd/system/ipsync.service` (`0644`)
  - `packaging/deb/postinst`, `prerm`, `postrm` → copied to `DEBIAN/` (`0755`)

- [ ] **Step 1: Create `packaging/deb/config.yaml.example`**

Create a clean, commented sample YAML config matching `README.md` (`config.pooling: 5m`, Cloudflare + UniFi providers using `example.com` and placeholder tokens, and sample watchers). Verify it parses as valid YAML and contains no real hostnames or secrets.

- [ ] **Step 2: Create `packaging/deb/ipsync.service`**

Create the systemd unit file matching `README.md`:
- `[Unit]`: `Description=ipsync Dynamic DNS and IP Synchronization Client`, `After=network-online.target`, `Wants=network-online.target`
- `[Service]`: `Type=notify`, `ExecStart=/usr/local/bin/ipsync --config /etc/ipsync/config.yaml`, `Restart=on-failure`, `RestartSec=10`
- `[Install]`: `WantedBy=multi-user.target`

- [ ] **Step 3: Create maintainer scripts `postinst`, `prerm`, and `postrm`**

All three must use `#!/bin/sh` and `set -e`:
- `packaging/deb/postinst`: On `configure`, if `[ -d /run/systemd/system ]`, run `systemctl daemon-reload || true`. Print a short message telling the user to edit `/etc/ipsync/config.yaml` and run `sudo systemctl enable --now ipsync`. Must **not** call `systemctl enable` or `systemctl start`.
- `packaging/deb/prerm`: On `remove` only (not `upgrade`), if `[ -d /run/systemd/system ]`, run `systemctl stop ipsync.service || true` and `systemctl disable ipsync.service || true`.
- `packaging/deb/postrm`: On `remove|purge`, if `[ -d /run/systemd/system ]`, run `systemctl daemon-reload || true`.

Mark all three executable (`chmod 755`).

- [ ] **Step 4: Verify syntax and constraints on static assets**

Run:
```bash
sh -n packaging/deb/postinst packaging/deb/prerm packaging/deb/postrm
! grep -E 'systemctl[[:space:]]+(enable|start)' packaging/deb/postinst
grep -q '\[ -d /run/systemd/system \]' packaging/deb/postinst
grep -q '\[ -d /run/systemd/system \]' packaging/deb/prerm
grep -q '\[ -d /run/systemd/system \]' packaging/deb/postrm
grep -q 'ExecStart=/usr/local/bin/ipsync --config /etc/ipsync/config.yaml' packaging/deb/ipsync.service
```
Expected: All commands exit `0`.

- [ ] **Step 5: Commit**

```bash
git add docs/superpowers/specs/2026-12-17-deb-packaging-design.md docs/superpowers/plans/2026-12-17-deb-packaging.md packaging/deb/config.yaml.example packaging/deb/ipsync.service packaging/deb/postinst packaging/deb/prerm packaging/deb/postrm
git commit -m "feat(deb): add Debian packaging assets and maintainer scripts"
```

---

### Task 2: `build-deb.sh` Package Builder & Test Suite

**Files:**
- Create: `packaging/deb/test-build-deb.sh`
- Create: `packaging/deb/build-deb.sh`

**Interfaces:**
- Consumes: Task 1 static files in `packaging/deb/`.
- Produces:
  - `packaging/deb/build-deb.sh <arch> <version> <binary-path> [output-dir]`
    - `<arch>`: `x64` (maps to Debian `amd64`) or `arm64` (maps to Debian `arm64`)
    - `<version>`: Debian version string starting with a digit (e.g., `0.0.1`)
    - `<binary-path>`: path to compiled Linux binary
    - `[output-dir]`: optional directory (defaults to `.`)
    - Writes `<output-dir>/ipsync-<arch>-<version>.deb` via `dpkg-deb --root-owner-group --build`.

- [ ] **Step 1: Write the failing test script `packaging/deb/test-build-deb.sh`**

Create `packaging/deb/test-build-deb.sh` (`chmod 755`) that injects a stub `dpkg-deb` into a temporary `PATH` directory. The stub validates it was invoked with `--root-owner-group --build <stage_dir> <out_deb>`, copies `<stage_dir>` to a capture path for inspection, and touches `<out_deb>`.

Tests to assert:
1. `build-deb.sh x64 0.0.1 <dummy-bin> <out-dir>` exits `0`, produces `<out-dir>/ipsync-x64-0.0.1.deb`, and staged tree has:
   - `usr/local/bin/ipsync` with mode `755`
   - `etc/ipsync/config.yaml` with mode `600`
   - `lib/systemd/system/ipsync.service` with mode `644`
   - `DEBIAN/postinst`, `DEBIAN/prerm`, `DEBIAN/postrm` with mode `755`
   - `DEBIAN/conffiles` containing `/etc/ipsync/config.yaml`
   - `DEBIAN/control` containing `Package: ipsync`, `Version: 0.0.1`, `Architecture: amd64`
2. `build-deb.sh arm64 1.2.3 <dummy-bin> <out-dir>` exits `0`, produces `<out-dir>/ipsync-arm64-1.2.3.deb`, and `DEBIAN/control` contains `Version: 1.2.3` and `Architecture: arm64`.
3. `build-deb.sh marm64 0.0.1 <dummy-bin> <out-dir>` exits non-zero (invalid arch).
4. `build-deb.sh x64 v0.0.1 <dummy-bin> <out-dir>` exits non-zero (leading `v` rejected).
5. `build-deb.sh x64 0.0.1 /nonexistent/bin <out-dir>` exits non-zero (missing binary).

Use portable octal permission lookup (`stat -f '%Lp'` on macOS, `stat -c '%a'` on Linux).

- [ ] **Step 2: Run test script to verify it fails**

Run: `bash packaging/deb/test-build-deb.sh`
Expected: FAIL because `packaging/deb/build-deb.sh` does not exist yet.

- [ ] **Step 3: Implement `packaging/deb/build-deb.sh`**

Create `packaging/deb/build-deb.sh` (`chmod 755`, `#!/usr/bin/env bash`, `set -euo pipefail`):
- Validate 3 or 4 positional args (`<arch> <version> <binary-path> [output-dir]`).
- Map `<arch>`: `x64` → `amd64`, `arm64` → `arm64`; exit 1 on any other value.
- Validate `<version>` matches `^[0-9][0-9A-Za-z.+~:-]*$`; exit 1 otherwise.
- Validate `<binary-path>` is an existing regular file.
- Resolve script directory so static assets are always found regardless of caller's `PWD`.
- Create temp staging directory with `mktemp -d` and `trap 'rm -rf "$STAGE_DIR"' EXIT`.
- Install files with exact modes:
  - `install -d -m 0755 "$STAGE_DIR/usr/local/bin" "$STAGE_DIR/etc/ipsync" "$STAGE_DIR/lib/systemd/system" "$STAGE_DIR/DEBIAN"`
  - `install -m 0755 "$BINARY_PATH" "$STAGE_DIR/usr/local/bin/ipsync"`
  - `install -m 0600 "$SCRIPT_DIR/config.yaml.example" "$STAGE_DIR/etc/ipsync/config.yaml"`
  - `install -m 0644 "$SCRIPT_DIR/ipsync.service" "$STAGE_DIR/lib/systemd/system/ipsync.service"`
  - `install -m 0755 "$SCRIPT_DIR/postinst" "$STAGE_DIR/DEBIAN/postinst"`
  - `install -m 0755 "$SCRIPT_DIR/prerm" "$STAGE_DIR/DEBIAN/prerm"`
  - `install -m 0755 "$SCRIPT_DIR/postrm" "$STAGE_DIR/DEBIAN/postrm"`
- Write `DEBIAN/conffiles` containing `/etc/ipsync/config.yaml`.
- Compute `Installed-Size` in KiB (`du -sk "$STAGE_DIR" | cut -f1`) and write `DEBIAN/control` (`Package: ipsync`, `Version`, `Section: net`, `Priority: optional`, `Architecture`, `Installed-Size`, `Maintainer: Eduardo Sousa <ecsousa@users.noreply.github.com>`, `Homepage: https://github.com/ecsousa/ipsync`, `Description`).
- Run `dpkg-deb --root-owner-group --build "$STAGE_DIR" "$OUTPUT_DIR/ipsync-${ARCH}-${VERSION}.deb"`.

- [ ] **Step 4: Run test script and syntax check to verify it passes**

Run:
```bash
bash -n packaging/deb/build-deb.sh
bash packaging/deb/test-build-deb.sh
```
Expected: All assertions PASS, exit `0`.

- [ ] **Step 5: Commit**

```bash
git add packaging/deb/build-deb.sh packaging/deb/test-build-deb.sh
git commit -m "feat(deb): add dpkg-deb build script and verification tests"
```

---

### Task 3: GitHub Actions `build-deb` Workflow Job

**Files:**
- Modify: `.github/workflows/build.yml`

**Interfaces:**
- Consumes:
  - `build-binaries` job artifacts `ipsync-linux-x64` and `ipsync-linux-arm64`.
  - `packaging/deb/build-deb.sh <arch> <version> <binary-path> <output-dir>` (Task 2).
- Produces:
  - Workflow artifacts `ipsync-x64-{version}.deb` and `ipsync-arm64-{version}.deb`.
  - GitHub Release assets `ipsync-x64-{version}.deb` and `ipsync-arm64-{version}.deb` on tag/release triggers.

- [ ] **Step 1: Add `build-deb` job to `.github/workflows/build.yml`**

Add a `build-deb` job after `build-binaries`:
- `name: Build Debian Packages`
- `needs: build-binaries`
- `runs-on: ubuntu-latest`
- `permissions: contents: write`
- Steps:
  1. `actions/checkout@v5`
  2. Resolve version (`id: version`):
     - If `github.event_name == 'release'` and `github.event.release.tag_name` is set, strip leading `v` from `tag_name`.
     - Else if `github.ref` starts with `refs/tags/`, strip leading `v` from `github.ref_name`.
     - Else extract `version` from `Cargo.toml` (`grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/'`).
     - Write `version=<value>` to `$GITHUB_OUTPUT`.
  3. Download `ipsync-linux-x64` and `ipsync-linux-arm64` artifacts via two `actions/download-artifact@v4` steps (each specifying `name:` and `path: dist-bins`), placing them at `dist-bins/ipsync-linux-x64` and `dist-bins/ipsync-linux-arm64`.
  4. Run `packaging/deb/test-build-deb.sh` (fast sanity check) and then build both packages:
     ```bash
     mkdir -p dist-deb
     packaging/deb/build-deb.sh x64 "${{ steps.version.outputs.version }}" dist-bins/ipsync-linux-x64 dist-deb
     packaging/deb/build-deb.sh arm64 "${{ steps.version.outputs.version }}" dist-bins/ipsync-linux-arm64 dist-deb
     ```
  5. Verify built `.deb` packages with real `dpkg-deb`:
     - For both `x64` (`amd64`) and `arm64` (`arm64`):
       - Print `dpkg-deb --info` and `dpkg-deb --contents`.
       - Assert `dpkg-deb -f "$deb" Architecture` matches expected Debian arch (`amd64` / `arm64`).
       - Assert `dpkg-deb -f "$deb" Version` matches `${{ steps.version.outputs.version }}`.
       - Assert `dpkg-deb --contents "$deb"` contains:
         - `-rwxr-xr-x root/root .* ./usr/local/bin/ipsync`
         - `-rw------- root/root .* ./etc/ipsync/config.yaml`
         - `-rw-r--r-- root/root .* ./lib/systemd/system/ipsync.service`
  6. Upload both `.deb` files as workflow artifacts (`actions/upload-artifact@v4`) — one per arch (`ipsync-x64-${{ steps.version.outputs.version }}.deb` and `ipsync-arm64-${{ steps.version.outputs.version }}.deb`).
  7. Upload both `.deb` files as GitHub Release assets via `softprops/action-gh-release@v2` when `startsWith(github.ref, 'refs/tags/') || github.event_name == 'release'`, with `files: dist-deb/*.deb`.

- [ ] **Step 2: Validate workflow YAML and run local tests**

Run:
```bash
python3 -c "import yaml; yaml.safe_load(open('.github/workflows/build.yml'))" 2>/dev/null || python3 -c "open('.github/workflows/build.yml').read()"
bash packaging/deb/test-build-deb.sh
cargo test --all-targets
```
Expected: Workflow YAML parses cleanly (or verify with `ruby -ryaml -e "YAML.load_file('.github/workflows/build.yml')"` since macOS ships Ruby with `psych`), `test-build-deb.sh` passes, and `cargo test --all-targets` passes.

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/build.yml
git commit -m "ci: add Debian .deb package build and release job"
```
