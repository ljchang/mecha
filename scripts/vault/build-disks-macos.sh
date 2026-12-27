#!/usr/bin/env bash
# Builds what a signed-in site's VM starts from on a Mac
# (docs/SITE-SESSIONS-DESIGN.md §3), into a directory:
#
#   scripts/vault/build-disks-macos.sh <directory>
#
# Run as yourself, never with sudo. It needs Apple's `container` running, to
# build with; the vault itself never uses `container`. What it leaves there:
# mecha-vault-vm (signed for the one entitlement it needs), kernel,
# system.erofs, browser.erofs, browser.version and blank.ext4. It installs
# nothing: `sudo scripts/vault/install-macos.sh --site <directory>` does.
set -euo pipefail

die() { echo "build-disks: $*" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || die "this is for a Mac"
[ "$(id -u)" != 0 ] || die "run this as yourself, not with sudo"
[ $# = 1 ] || die "usage: $0 <directory>"
mkdir -p "$1"
out=$(cd "$1" && pwd)
root=$(cd "$(dirname "$0")/../.." && pwd)
container=/usr/local/bin/container
[ -x "$container" ] || die "Apple's container is not at $container"

# The kernel is the one `container` installs, proven by the hash mecha's
# open browser pins.
pin() { sed -n "s/^pub const $1: &str = *\"\(.*\)\";/\1/p;/^pub const $1: &str =\$/{n;s/^ *\"\(.*\)\";/\1/p;}" "$root/mecha-core/src/browser/vm.rs"; }
name=$(pin KERNEL_NAME) want=$(pin KERNEL_SHA256)
[ -n "$name" ] && [ -n "$want" ] || die "cannot read the kernel's pin"
kernel="$HOME/Library/Application Support/com.apple.container/kernels/$name"
[ -f "$kernel" ] || die "no $name; run: container system kernel set --recommended"
[ "$(shasum -a 256 "$kernel" | cut -d' ' -f1)" = "$want" ] || die "$name is not the pinned kernel"

(cd "$root" && cargo build --release --locked -p mecha-vault --bin mecha-vault --bin mecha-vault-vm)
target=${CARGO_TARGET_DIR:-$root/target}

work=$(mktemp -d)
tag=mecha-vault-disks:$$
trap 'rm -rf "$work"; "$container" image delete "$tag" >/dev/null 2>&1 || true' EXIT
mkdir -p "$work/inside/src"
cp "$root/mecha-vault/disk/Containerfile" "$work/"
cp "$root/mecha-vault/disk/init.Cargo.toml" "$work/inside/Cargo.toml"
cp "$root/mecha-vault/disk/init.Cargo.lock" "$work/inside/Cargo.lock"
cp "$root/mecha-vault/disk/init.rs" "$work/inside/src/main.rs"
cp "$root/mecha-core/src/browser/relay.rs" "$root/mecha-core/src/browser/inside.rs" \
  "$root/mecha-vault/src/site/screen.rs" "$work/inside/src/"
"$target/release/mecha-vault" browser-policy > "$work/policy.json"
"$target/release/mecha-vault" window-files "$work/window"
"$container" build -t "$tag" -f "$work/Containerfile" "$work"
"$container" run --rm --network none -v "$out:/out" "$tag" \
  sh -c 'cp --sparse=always /disks/* /out/'

version=$(sed -n 's#.*/chrome-for-testing-public/\([0-9.]*\)/linux-arm64/.*#\1#p' "$root/mecha-vault/disk/Containerfile")
[ -n "$version" ] || die "cannot read the browser's version"
[ "$(printf '%s\n' "$version" | wc -l)" -eq 1 ] || die "the Containerfile names more than one browser"
printf '%s\n' "$version" > "$out/browser.version"
cp "$kernel" "$out/kernel"
cp "$target/release/mecha-vault-vm" "$out/mecha-vault-vm"
cat > "$work/entitlements.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.virtualization</key><true/></dict></plist>
P
codesign --force --sign - --entitlements "$work/entitlements.plist" "$out/mecha-vault-vm"
echo "built in $out:"
ls -l "$out"
