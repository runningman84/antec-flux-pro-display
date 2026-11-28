#!/bin/bash
set -euo pipefail

# Installs af-pro-display on Bazzite (or any other immutable/atomic Linux distro).
# The .deb package does not work there, so this installs the bare binary into
# /usr/local and sets up the udev rule and systemd unit in /etc.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/runningman84/antec-flux-pro-display/refs/heads/main/.ci/install-bazzite.sh | sudo bash

BASE_URL="https://github.com/runningman84/antec-flux-pro-display/releases/latest/download/"
BIN="af-pro-display"
BIN_PATH="/usr/local/bin/${BIN}"
UNIT_PATH="/etc/systemd/system/${BIN}.service"
UDEV_PATH="/etc/udev/rules.d/99-${BIN}.rules"

if [[ $EUID -ne 0 ]]; then
    echo "This script must be run as root:" >&2
    echo "  curl -fsSL https://raw.githubusercontent.com/runningman84/antec-flux-pro-display/refs/heads/main/.ci/install-bazzite.sh | sudo bash" >&2
    exit 1
fi

tmp_dir=$(mktemp -d)
trap 'rm -rf "$tmp_dir"' EXIT
cd "$tmp_dir"

echo "Downloading ${BIN}..."
curl -fsSL -O "${BASE_URL}/${BIN}"
curl -fsSL -O "${BASE_URL}/${BIN}.sha256"

echo "Verifying checksum..."
sha256sum -c "${BIN}.sha256"

echo "Installing binary to ${BIN_PATH}..."
install -m 0755 "${BIN}" "${BIN_PATH}"

echo "Installing udev rule to ${UDEV_PATH}..."
install -D -m 0644 /dev/stdin "${UDEV_PATH}" <<'EOF'
SUBSYSTEM=="usb", ATTR{idVendor}=="2022", ATTR{idProduct}=="0522", MODE="0666"
EOF

echo "Installing systemd unit to ${UNIT_PATH}..."
install -D -m 0644 /dev/stdin "${UNIT_PATH}" <<EOF
[Unit]
Description=Antec Flux Pro Display Service
StartLimitIntervalSec=0

[Service]
Type=simple
ExecStart=${BIN_PATH}
Restart=always
RestartSec=5
ProtectSystem=strict
ProtectHome=false
PrivateTmp=true
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
EOF

echo "Reloading udev rules..."
udevadm control --reload-rules || true
udevadm trigger || true

echo "Enabling and starting service..."
systemctl daemon-reload
systemctl enable --now "${BIN}.service"

echo
systemctl status "${BIN}.service" --no-pager || true
echo
echo "Done. Follow logs with: journalctl -u ${BIN}.service -f"
