#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BUILD_SCRIPT="$SCRIPT_DIR/build-deb.sh"

TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "$TMP_ROOT"' EXIT

STUB_BIN="$TMP_ROOT/bin"
CAPTURE_DIR="$TMP_ROOT/capture"
OUT_DIR="$TMP_ROOT/out"
DUMMY_BINARY="$TMP_ROOT/ipsync-dummy"

mkdir -p "$STUB_BIN" "$OUT_DIR"
printf '#!/bin/sh\necho dummy\n' > "$DUMMY_BINARY"
chmod 755 "$DUMMY_BINARY"

# Stub dpkg-deb that verifies arguments and captures the staged directory tree
cat > "$STUB_BIN/dpkg-deb" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [ "$#" -ne 4 ] || [ "$1" != "--root-owner-group" ] || [ "$2" != "--build" ]; then
    echo "unexpected dpkg-deb args: $*" >&2
    exit 1
fi
STAGE_SRC="$3"
OUT_FILE="$4"
rm -rf "$DEB_TEST_CAPTURE_DIR"
cp -R -p "$STAGE_SRC" "$DEB_TEST_CAPTURE_DIR"
mkdir -p "$(dirname "$OUT_FILE")"
: > "$OUT_FILE"
EOF
chmod 755 "$STUB_BIN/dpkg-deb"

file_mode() {
    local path="$1"
    if stat -f '%Lp' "$path" >/dev/null 2>&1; then
        stat -f '%Lp' "$path"
    else
        stat -c '%a' "$path"
    fi
}

assert_eq() {
    local expected="$1"
    local actual="$2"
    local msg="$3"
    if [ "$expected" != "$actual" ]; then
        echo "FAIL: $msg (expected '$expected', got '$actual')" >&2
        exit 1
    fi
}

assert_grep() {
    local pattern="$1"
    local file="$2"
    local msg="$3"
    if ! grep -Eq "$pattern" "$file"; then
        echo "FAIL: $msg (pattern '$pattern' not found in $file)" >&2
        exit 1
    fi
}

assert_fails() {
    local desc="$1"
    shift
    if "$@" >/dev/null 2>&1; then
        echo "FAIL: expected failure for: $desc" >&2
        exit 1
    fi
}

export PATH="$STUB_BIN:$PATH"
export DEB_TEST_CAPTURE_DIR="$CAPTURE_DIR"

# Test 1: x64 build produces ipsync-x64-0.0.1.deb with amd64 control and exact modes
"$BUILD_SCRIPT" x64 0.0.1 "$DUMMY_BINARY" "$OUT_DIR"
test -f "$OUT_DIR/ipsync-x64-0.0.1.deb"
assert_eq "755" "$(file_mode "$CAPTURE_DIR")" "staging root mode"
assert_eq "755" "$(file_mode "$CAPTURE_DIR/usr/local/bin/ipsync")" "binary mode"
assert_eq "600" "$(file_mode "$CAPTURE_DIR/etc/ipsync/config.yaml")" "config.yaml mode"
assert_eq "644" "$(file_mode "$CAPTURE_DIR/lib/systemd/system/ipsync.service")" "ipsync.service mode"
assert_eq "755" "$(file_mode "$CAPTURE_DIR/DEBIAN/postinst")" "postinst mode"
assert_eq "755" "$(file_mode "$CAPTURE_DIR/DEBIAN/prerm")" "prerm mode"
assert_eq "755" "$(file_mode "$CAPTURE_DIR/DEBIAN/postrm")" "postrm mode"
assert_grep '^/etc/ipsync/config\.yaml$' "$CAPTURE_DIR/DEBIAN/conffiles" "conffiles entry"
assert_grep '^Package: ipsync$' "$CAPTURE_DIR/DEBIAN/control" "control Package"
assert_grep '^Version: 0\.0\.1$' "$CAPTURE_DIR/DEBIAN/control" "control Version"
assert_grep '^Architecture: amd64$' "$CAPTURE_DIR/DEBIAN/control" "control Architecture (x64 -> amd64)"
assert_grep '^Installed-Size: [0-9]+$' "$CAPTURE_DIR/DEBIAN/control" "control Installed-Size"

# Test 2: arm64 build produces ipsync-arm64-1.2.3.deb with arm64 control
"$BUILD_SCRIPT" arm64 1.2.3 "$DUMMY_BINARY" "$OUT_DIR"
test -f "$OUT_DIR/ipsync-arm64-1.2.3.deb"
assert_grep '^Version: 1\.2\.3$' "$CAPTURE_DIR/DEBIAN/control" "control Version arm64"
assert_grep '^Architecture: arm64$' "$CAPTURE_DIR/DEBIAN/control" "control Architecture arm64"

# Test 3: invalid arch rejected
assert_fails "invalid arch marm64" "$BUILD_SCRIPT" marm64 0.0.1 "$DUMMY_BINARY" "$OUT_DIR"

# Test 4: leading 'v' in version rejected
assert_fails "leading v in version" "$BUILD_SCRIPT" x64 v0.0.1 "$DUMMY_BINARY" "$OUT_DIR"

# Test 5: missing binary rejected
assert_fails "missing binary" "$BUILD_SCRIPT" x64 0.0.1 "$TMP_ROOT/does-not-exist" "$OUT_DIR"

# Test 6: postinst prints setup instructions on fresh install only and calls try-restart on upgrade
FRESH_OUT="$("$SCRIPT_DIR/postinst" configure "")"
echo "$FRESH_OUT" | grep -q "Edit /etc/ipsync/config.yaml"
UPGRADE_OUT="$("$SCRIPT_DIR/postinst" configure "0.0.1")"
assert_eq "" "$UPGRADE_OUT" "postinst upgrade output should be empty"
assert_grep 'systemctl try-restart ipsync\.service' "$SCRIPT_DIR/postinst" "postinst try-restart on upgrade"

echo "PASS: all build-deb.sh tests passed (6/6)"
