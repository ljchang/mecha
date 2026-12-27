#!/usr/bin/env bash
# Lays out the first program of a site's VM (mecha-vault/disk/init.rs) as the
# package it is built as, apart from the workspace:
#
#   scripts/vault/lay-out-init.sh <directory>
#
# build-disks-macos.sh builds a disk from it, and CI checks that it compiles:
# it shares files with the vault, and a line only the vault could compile
# reached main and broke every new disk.
set -euo pipefail

[ $# = 1 ] || { echo "usage: $0 <directory>" >&2; exit 1; }
root=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$1/src"
cp "$root/mecha-vault/disk/init.Cargo.toml" "$1/Cargo.toml"
cp "$root/mecha-vault/disk/init.Cargo.lock" "$1/Cargo.lock"
cp "$root/mecha-vault/disk/init.rs" "$1/src/main.rs"
cp "$root/mecha-core/src/browser/relay.rs" "$root/mecha-core/src/browser/inside.rs" \
  "$root/mecha-vault/src/site/screen.rs" "$1/src/"
