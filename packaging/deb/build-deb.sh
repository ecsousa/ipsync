#!/usr/bin/env bash
set -euo pipefail

usage() {
    echo "Usage: $0 <arch> <version> <binary-path> [output-dir]" >&2
    echo "  <arch>:        x64 | arm64" >&2
    echo "  <version>:     Debian version starting with a digit (e.g. 0.0.1)" >&2
    echo "  <binary-path>: Path to compiled Linux ipsync binary" >&2
    echo "  [output-dir]:  Output directory for .deb file (default: .)" >&2
    exit 1
}

if [ "$#" -lt 3 ] || [ "$#" -gt 4 ]; then
    usage
fi

ARCH="$1"
VERSION="$2"
BINARY_PATH="$3"
OUTPUT_DIR="${4:-.}"

case "$ARCH" in
    x64)
        DEB_ARCH="amd64"
        ;;
    arm64)
        DEB_ARCH="arm64"
        ;;
    *)
        echo "Error: unsupported architecture '$ARCH' (expected 'x64' or 'arm64')" >&2
        exit 1
        ;;
esac

if ! [[ "$VERSION" =~ ^[0-9][0-9A-Za-z.+~:-]*$ ]]; then
    echo "Error: invalid Debian version '$VERSION' (must start with a digit; strip any leading 'v')" >&2
    exit 1
fi

if [ ! -f "$BINARY_PATH" ]; then
    echo "Error: binary not found at '$BINARY_PATH'" >&2
    exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT
STAGE_DIR="$WORK_DIR/pkg"
install -d -m 0755 "$STAGE_DIR"

install -d -m 0755 \
    "$STAGE_DIR/usr/local/bin" \
    "$STAGE_DIR/etc/ipsync" \
    "$STAGE_DIR/lib/systemd/system" \
    "$STAGE_DIR/DEBIAN"

install -m 0755 "$BINARY_PATH" "$STAGE_DIR/usr/local/bin/ipsync"
install -m 0600 "$SCRIPT_DIR/config.yaml.example" "$STAGE_DIR/etc/ipsync/config.yaml"
install -m 0644 "$SCRIPT_DIR/ipsync.service" "$STAGE_DIR/lib/systemd/system/ipsync.service"

install -m 0755 "$SCRIPT_DIR/postinst" "$STAGE_DIR/DEBIAN/postinst"
install -m 0755 "$SCRIPT_DIR/prerm" "$STAGE_DIR/DEBIAN/prerm"
install -m 0755 "$SCRIPT_DIR/postrm" "$STAGE_DIR/DEBIAN/postrm"

cat > "$STAGE_DIR/DEBIAN/conffiles" <<'EOF'
/etc/ipsync/config.yaml
EOF

INSTALLED_SIZE="$(du -sk "$STAGE_DIR" | awk '{print $1}')"

cat > "$STAGE_DIR/DEBIAN/control" <<EOF
Package: ipsync
Version: ${VERSION}
Section: net
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_SIZE}
Maintainer: Eduardo Sousa <ecsousa@users.noreply.github.com>
Homepage: https://github.com/ecsousa/ipsync
Description: Cross-platform Dynamic DNS and IP synchronization client
 ipsync decouples IP sources from IP targets, filters discovered IPv4/IPv6
 addresses using CIDR prefixes or bitmasks, and synchronizes changes across
 DNS records and VPN endpoints.
EOF

mkdir -p "$OUTPUT_DIR"
OUT_DEB="${OUTPUT_DIR%/}/ipsync-${ARCH}-${VERSION}.deb"
dpkg-deb --root-owner-group --build "$STAGE_DIR" "$OUT_DEB"
echo "Built $OUT_DEB"
