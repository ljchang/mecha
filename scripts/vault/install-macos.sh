#!/usr/bin/env bash
# Installs the vault's service on a Mac, or updates its binary
# (docs/VAULT-DESIGN.md §12, V13, V21). The Mac sibling of install.sh: the
# same parts in their Mac form, the same checks and the same refusals.
#
#   cargo build --release -p mecha-vault
#   sudo scripts/vault/install-macos.sh --binary target/release/mecha-vault
#
# Run it again the same way after a rebuild: it replaces the binary and
# restarts the service, and it never makes a second key.
#
# What it leaves on the Mac:
#
#   a hidden system user `_mechavault`, its own group, no shell, no password
#   /usr/local/bin/mecha-vault                root's, so no process of the
#                                             owner's can replace what holds
#                                             the secrets
#   /usr/local/bin/mecha-vault-relay          with --relay: what mecha starts
#                                             to reach the socket; root's
#   /var/db/mecha-vault/                      the vault user's alone (0700):
#     vault.key                               its key, 32 bytes, 0600, kept
#                                             out of Time Machine (V21)
#     entries/                                the entries
#   /etc/mecha-vault-vendors/                 the vendors' definitions, as
#                                             files only root can write
#   /Library/LaunchDaemons/mecha.vault.plist  the service, as its own user,
#                                             under a Seatbelt profile, on a
#                                             socket launchd makes for the
#                                             owner alone (0600)
#   /usr/local/libexec/mecha-vault-site/      with --site: what a signed-in
#                                             site's browser starts from
#                                             (docs/SITE-SESSIONS-DESIGN.md);
#                                             root's. The vault then starts
#                                             at boot, and keeps that browser
#                                             up to date by itself
#   /etc/sudoers.d/mecha-vault                sudo asks for the password every
#                                             time for this one command
#
# It refuses to install with FileVault off, since the key is a plain file
# only FileVault keeps from a copied disk; --allow-no-filevault takes that
# risk, and the vault then warns of it at every start.
#
# To see the two files it would write, as any user and changing nothing:
#
#   scripts/vault/install-macos.sh --render DIR --owner NAME
#
# To put a vendor's definition in place, once the vault is installed:
#
#   sudo scripts/vault/install-macos.sh --vendor FILE
#
# To put in place the program mecha starts to reach the vault:
#
#   sudo scripts/vault/install-macos.sh --relay target/release/mecha-vault-relay
#
# To give the vault its own browser, with the vault or once it is installed,
# from the folder scripts/vault/build-disks-macos.sh made (without sudo):
#
#   sudo scripts/vault/install-macos.sh --site DIR
#
# To give the vault its own page, at an address of its own (a port no other
# page has, since the port is what keeps other pages' scripts out of it):
#
#   sudo scripts/vault/install-macos.sh --page https://NAME.TAILNET.ts.net:8445
#
# This script asks for nothing secret and reads none. The key is made here
# from the system's random bytes, straight into a file only the vault's
# user can read.
set -euo pipefail

VAULT_USER=_mechavault
BIN=/usr/local/bin/mecha-vault
RELAY_BIN=/usr/local/bin/mecha-vault-relay
SITE_DIR=/usr/local/libexec/mecha-vault-site
SITE_FILES='mecha-vault-vm kernel system.erofs browser.erofs blank.ext4 browser.version'
# The one path every client looks at, compiled into the binary too and
# compared below. /var/run is emptied at boot; launchd makes it again.
SOCKET=/var/run/mecha-vault.sock
HOME_DIR=/var/db/mecha-vault
STORE=$HOME_DIR/entries
KEY=$HOME_DIR/vault.key
VENDORS=/etc/mecha-vault-vendors
LABEL=mecha.vault
PLIST=/Library/LaunchDaemons/$LABEL.plist
SUDOERS=/etc/sudoers.d/mecha-vault

die() {
  echo "install-macos.sh: $*" >&2
  exit 1
}

# As install.sh: what `sudo -n <the vault's command>` showed.
sudo_verdict() {
  local status=$1 said=$2
  if [ "$status" = 0 ]; then
    echo no
  elif printf '%s' "$said" | grep -qi 'password is required'; then
    echo yes
  else
    echo unknown
  fi
}

# Why a directory is not root's alone, or nothing when it is. A Mac's
# access lists are read with `ls -led`, whose lines after the first are
# the list's entries. An entry that allows anything is refused, as
# install.sh refuses any `getfacl` entry; a deny grants nobody anything,
# and macOS ships them (`everyone deny delete`), so it is not. The second
# argument is whose it should be.
not_roots_alone() {
  local dir=$1 whose=${2:-0}
  [ -d "$dir" ] || { echo "there is no $dir"; return; }
  [ "$(stat -f %u "$dir")" = "$whose" ] || { echo "$dir is not root's"; return; }
  case "$(stat -f %Sp "$dir")" in
    ?????w????|????????w?) echo "$dir can be written by others than root"; return ;;
  esac
  local lists
  if ! lists=$(ls -led "$dir" 2>&1); then
    echo "the access lists on $dir could not be read: $lists"
  elif printf '%s\n' "$lists" | tail -n +2 | grep -Eqv '^ *[0-9]+: [^ ]+( [a-z_]+)* deny '; then
    echo "$dir has an access list that allows beyond its mode; see: ls -led $dir"
  fi
}

# The same, for a directory and every directory above it. A symlink on the
# way (`/etc` is one) is followed to what it names.
not_roots_alone_to_the_top() {
  local dir why
  dir=$(cd "$1" 2>/dev/null && pwd -P) || { echo "there is no $1"; return; }
  while :; do
    why=$(not_roots_alone "$dir")
    if [ -n "$why" ]; then
      echo "$why"
      return
    fi
    [ "$dir" != / ] || return 0
    dir=$(dirname "$dir")
  done
}

# As install.sh: a file is the relay only if it looks for the vault at
# this socket and offers invoice_fetch when started.
not_the_relay() {
  local relay=$1
  "$relay" --help 2>/dev/null | grep -qF -- "$SOCKET" \
    || { echo "$relay does not look for the vault at $SOCKET"; return; }
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' \
    | "$relay" 2>/dev/null | grep -qF -- '"invoice_fetch"' \
    || echo "$relay does not offer invoice_fetch when it is started"
}

# Why what is in a folder ($1) is not what a site's browser starts from, or
# nothing. $2 is the kernel's sha256, as mecha pins it.
not_the_site_files() {
  local dir=$1 pin=$2 name
  for name in $SITE_FILES; do
    { [ -f "$dir/$name" ] && [ ! -L "$dir/$name" ] && [ -s "$dir/$name" ]; } \
      || { echo "there is no $name in $dir; build it with scripts/vault/build-disks-macos.sh, without sudo"; return; }
  done
  [ "$(shasum -a 256 "$dir/kernel" | cut -d' ' -f1)" = "$pin" ] \
    || { echo "the kernel in $dir is not the one mecha pins"; return; }
  [ "$(grep -c '' "$dir/browser.version")" = 1 ] \
    && grep -Eqx '[0-9]+(\.[0-9]+){3}' "$dir/browser.version" \
    || { echo "$dir/browser.version is not a version"; return; }
  codesign -d --entitlements - --xml "$dir/mecha-vault-vm" 2>/dev/null \
    | grep -qF com.apple.security.virtualization \
    || echo "$dir/mecha-vault-vm is not signed to start a VM"
}

# The kernel's sha256, from the source beside this script.
kernel_pin() {
  local source
  source=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/mecha-core/src/browser/vm.rs
  sed -n 's/^pub const KERNEL_SHA256: &str = *"\(.*\)";/\1/p;/^pub const KERNEL_SHA256: &str =$/{n;s/^ *"\(.*\)";/\1/p;}' "$source"
}

# Copied where only root can write, looked at there, and only then put in
# place whole: what was looked at is what is placed. A session that is
# running keeps the files it opened.
place_site() {
  local from=$1 parent new why name pin
  pin=$(kernel_pin)
  [ -n "$pin" ] || die "cannot read the kernel's pin"
  parent=$(dirname "$SITE_DIR")
  if [ ! -e "$parent" ]; then
    why=$(not_roots_alone_to_the_top "$(dirname "$parent")")
    [ -z "$why" ] || die "$why; the browser's files would not be root's alone"
    install -d -o root -g wheel -m 0755 "$parent"
  fi
  why=$(not_roots_alone_to_the_top "$parent")
  [ -z "$why" ] || die "$why; the browser's files would not be root's alone"
  new=$SITE_DIR.new
  rm -rf "$new"
  install -d -o root -g wheel -m 0700 "$new"
  for name in $SITE_FILES; do
    # A clone, where the filesystem has them: the empty disk is 2 GB and
    # holds nothing. A link is copied as a link, and refused below: one
    # followed as root could be any file here, made readable to everyone.
    cp -cRP "$from/$name" "$new/$name" 2>/dev/null || cp -RP "$from/$name" "$new/$name" \
      || die "could not copy $from/$name; build it with scripts/vault/build-disks-macos.sh, without sudo"
    chown -h root:wheel "$new/$name"
    chmod -h -N "$new/$name"
    chmod -h 0644 "$new/$name"
  done
  chmod -h 0755 "$new/mecha-vault-vm"
  why=$(not_the_site_files "$new" "$pin")
  if [ -n "$why" ]; then
    rm -rf "$new"
    die "$why; nothing was changed"
  fi
  chmod 0755 "$new"
  rm -rf "$SITE_DIR.old"
  [ ! -e "$SITE_DIR" ] || mv "$SITE_DIR" "$SITE_DIR.old"
  mv "$new" "$SITE_DIR"
  rm -rf "$SITE_DIR.old"
  echo "installed $SITE_DIR (Chrome $(cat "$SITE_DIR/browser.version"))"
}

place_relay() {
  local relay=$1 why
  [ -f "$relay" ] || die "there is no file $relay; build it first: cargo build --release -p mecha-vault"
  why=$(not_the_relay "$relay")
  [ -z "$why" ] || die "$why; it is not the relay this script installs"
  why=$(not_roots_alone_to_the_top "$(dirname "$RELAY_BIN")")
  [ -z "$why" ] || die "$why; the relay there would not be root's alone"
  install -o root -g wheel -m 0755 "$relay" "$RELAY_BIN.new"
  mv -f "$RELAY_BIN.new" "$RELAY_BIN"
  echo "installed $RELAY_BIN"
}

# A free id for the vault's user and its group, among the ids macOS keeps
# for system accounts (below 500), or nothing. From the top down, away from
# where Apple's own sit (`_oahd` is 441); the service refuses at every
# start a uid another account shares, should an update land one there.
# A `dscl` that fails is not an id that is free: the search's own status is
# read (0 with or without a match, measured), so a failure refuses by name
# and never plants a second account on a used id.
free_system_id() {
  local id user group
  for id in $(seq 499 -1 400); do
    user=$(dscl . -search /Users UniqueID "$id") \
      || die "dscl could not be asked whether uid $id is free"
    group=$(dscl . -search /Groups PrimaryGroupID "$id") \
      || die "dscl could not be asked whether gid $id is free"
    if [ -z "$user" ] && [ -z "$group" ]; then
      echo "$id"
      return
    fi
  done
}

# Why what is at the key's path ($1) is not a key root may touch, or
# nothing: a symlink, or anything else that is not a plain file. The
# vault's home is the vault user's, not root's, so that user can put a
# link there, and `chown`, `chmod` and a redirect all follow one: root
# would change, or write through to, whatever it names. Nothing there at
# all is fine; the key is then made.
not_a_plain_key() {
  if [ -L "$1" ]; then
    echo "$1 is a symlink, not the key; remove it and run again"
  elif [ -e "$1" ] && [ ! -f "$1" ]; then
    echo "$1 is not a plain file, so it is not the key; remove it and run again"
  fi
}

# Why an install is refused for what `fdesetup status` said ($1), or
# nothing. Only an answer that begins "FileVault is On" passes by itself:
# off, and an answer that could not be read, refuse unless
# --allow-no-filevault was given ($2 is `yes`).
filevault_refusal() {
  case "$1" in
    "FileVault is On"*) ;;
    *)
      [ "$2" = yes ] \
        || echo "FileVault is not on ($1): the vault's key would be readable from a copied disk. Turn FileVault on, or pass --allow-no-filevault to take that risk"
      ;;
  esac
}

# The Seatbelt profile the daemon runs under (VAULT-DESIGN.md §12.2, "No
# systemd hardening"): what Linux's unit gives the service by its
# Protect* lines, in a Mac's form. The service parses vendors' bytes in
# its own process, so this bounds a parser bug to the vault's own files.
# Deny by default over Apple's `system.sb` (the dyld cache, libSystem's
# own reads, and the account services the start's read of the accounts
# uses, opendirectoryd's `libinfo` among them), then only what was
# measured to be needed, each grant removed in turn on 2026-12-18:
#
#   - running the vault itself (`sandbox-exec` applies the profile, then
#     execs it) and `fdesetup`, which the start asks about FileVault;
#     `process-fork` to start it. Without the fork the start warns that
#     FileVault could not be read; nothing else may be run;
#   - `fdesetup`'s own needs: diskarbitrationd, the APFS user client and
#     metadata. Without any one of them it answers "Off" or nothing, and
#     the start warns (V22), so a missing grant is never a silent pass;
#   - the system's read-only trees and the devices every program opens;
#   - its own directory, read and written, the key's attribute that
#     keeps it out of Time Machine included; and the vendors' definitions,
#     read only. Nothing else is written, and no home's contents are
#     readable: metadata (a name, a size) is, everywhere, as path
#     resolution needs it, and the documents profile allows it too;
#   - the network for fetches: outbound TCP, and mDNSResponder's socket,
#     which is how a name resolves. Where a fetch may go is still the
#     vault's own check (`attach.rs`, mecha-netguard), as on Linux, where
#     the unit's address families do not narrow it either.
#
#   - `network-inbound` on the socket's own path. launchd hands a socket
#     over only to a process its sandbox lets take connections there:
#     without it `launch_activate_socket` failed with 159, "Sandbox
#     restriction", and the vault never served.
#   - `file-write-create` on the socket's directory, the directory itself
#     and nothing in it. launchd asks that too before it hands the socket
#     over: without it the same 159, with the sandbox's report naming the
#     directory (`deny(1) file-write-create /private/var/run`; on espeon,
#     2026-12-18, the first install under this profile, which the vault
#     never answered). It lets nothing be made there: a create is checked
#     against the new entry's own path, and a file or a directory made in
#     the socket's directory under this profile was refused, where the
#     same `touch` unconfined made it. macOS 26 does not ask for it (CI's
#     runner handed the socket over without it); 27 does.
#
# Paths are as the kernel resolves them: `/var` and `/etc` are links to
# `/private/…`, and a profile naming the link matches nothing. $1 is the
# binary, $2 the vault's home, $3 the definitions and $4 the socket, all
# canonical; a test names its own. $5 `bind` lets a test's service bind
# the socket for itself; the daemon's is launchd's, and it binds nothing.
# $6 is the folder a site's browser starts from, where there is one: the
# program that holds its VM may be run, and the folder read. That program
# inherits this profile, and starts its VM under it with nothing added.
daemon_profile() {
  local bin=$1 home=$2 vendors=$3 socket=$4 bind=${5:-} site=${6:-} port=${7:-}
  cat <<SB
(version 1)
(deny default)
(import "system.sb")
(allow file-read-metadata)
(allow process-exec (literal "$bin") (literal "/usr/bin/fdesetup"))
(allow process-fork)
(allow file-read* (subpath "/usr/lib") (subpath "/usr/share") (subpath "/System") (subpath "/private/var/db/timezone") (literal "/dev/null") (literal "/dev/random") (literal "/dev/urandom") (literal "$bin") (literal "/usr/bin/fdesetup"))
(allow file-write* (literal "/dev/null"))
(deny file-read-data file-read-xattr file-write* (subpath "/System/Volumes/Data"))
(allow file-read* file-write* (subpath "$home"))
(allow file-read* (subpath "$vendors"))
(allow mach-lookup (global-name "com.apple.DiskArbitration.diskarbitrationd"))
(allow iokit-open-user-client (iokit-user-client-class "AppleAPFSUserClient"))
(allow network-outbound (remote tcp) (literal "/private/var/run/mDNSResponder"))
(allow network-inbound (local unix-socket (path-literal "$socket")))
(allow file-write-create (literal "$(dirname "$socket")"))
SB
  if [ -n "$site" ]; then
    echo "(allow process-exec (literal \"$site/mecha-vault-vm\"))"
    echo "(allow file-read* (subpath \"$site\"))"
  fi
  # The page, on this machine alone: `tailscale serve` is what is outside.
  if [ -n "$port" ]; then
    echo "(allow network-bind (local tcp \"localhost:$port\"))"
    echo "(allow network-inbound (local tcp \"localhost:$port\"))"
  fi
  if [ "$bind" = bind ]; then
    echo "(allow network-bind (local unix-socket (path-literal \"$socket\")))"
  fi
}

# Why an address is not one the vault's page can have; nothing if it can.
# The vault reads it again and more closely (`passkey::Page`).
not_a_page() {
  [[ $1 =~ ^https://[a-z0-9.-]+\.[a-z0-9-]+:([0-9]{2,5})$ ]] \
    || { echo "$1 is not https://name:port, in small letters: the page needs a port of its own"; return; }
  local port=${BASH_REMATCH[1]}
  [ "$port" -ge 1024 ] && [ "$port" -le 65535 ] \
    || echo "the page's port is 1024 to 65535, and $port is not"
}

# The page's address in a daemon's file, or nothing.
page_of() {
  sed -n 's#^ *<string>--page</string><string>\(.*\)</string>$#\1#p' "$1"
}

# Sourced, this file gives its functions and does nothing: that is how they
# are tested. Run, it goes on.
if [ "${BASH_SOURCE[0]}" != "$0" ]; then
  return 0
fi

binary=
owner=${SUDO_USER:-}
render=
vendor=
relay=
site=
page=
allow_no_filevault=no
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary=${2:?--binary needs a path}; shift 2 ;;
    --owner)  owner=${2:?--owner needs a user name}; shift 2 ;;
    --render) render=${2:?--render needs a directory}; shift 2 ;;
    --vendor) vendor=${2:?--vendor needs a file}; shift 2 ;;
    --relay)  relay=${2:?--relay needs a path}; shift 2 ;;
    --site)   site=${2:?--site needs a directory}; shift 2 ;;
    --page)   page=${2:?--page needs an address}; shift 2 ;;
    --allow-no-filevault) allow_no_filevault=yes; shift ;;
    -h|--help) sed -n '2,67p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

[ "$(uname -s)" = Darwin ] || die "this is the Mac's installer; on Linux use scripts/vault/install.sh"

if [ -n "$render" ] && [ -n "$relay" ]; then
  die "--render places nothing, so --relay beside it would be dropped; give them apart"
fi

# ---- one vendor's definition, and nothing else -----------------------------

if [ -n "$vendor" ] && [ -n "$relay$site$page" ]; then
  die "--vendor places a definition and nothing else, so --relay, --site or --page beside it would be dropped; give them apart"
fi
if [ -n "$vendor" ]; then
  [ "$(id -u)" = 0 ] || die "this needs root: sudo $0 --vendor $vendor"
  [ -x "$BIN" ] || die "the vault is not installed; run with --binary first"
  [ -d "$VENDORS" ] || die "there is no $VENDORS; run with --binary first"
  [ -f "$vendor" ] || die "there is no file $vendor"
  why=$(not_roots_alone_to_the_top "$VENDORS")
  [ -z "$why" ] || die "$why; a definition there would not be root's alone"
  name=$(basename "$vendor")
  staged=$(mktemp -d)
  trap 'rm -rf "$staged"' EXIT
  install -o root -g wheel -m 0644 "$vendor" "$staged/$name"
  "$BIN" vendors --check "$staged/$name" || die "nothing was changed"
  install -o root -g wheel -m 0644 "$staged/$name" "$VENDORS/.$name.new"
  mv -f "$VENDORS/.$name.new" "$VENDORS/$name"
  echo "placed $VENDORS/$name"
  echo "an entry for this vendor is approved against this file: one approved before now needs approving again"
  exit 0
fi

# ---- the relay alone, beside a vault already installed ---------------------

if [ -n "$relay" ] && [ -z "$binary" ] && [ -z "$site$page" ]; then
  [ "$(id -u)" = 0 ] || die "this needs root: sudo $0 --relay $relay"
  [ -x "$BIN" ] || die "the vault is not installed; run with --binary first"
  place_relay "$relay"
  exit 0
fi

# ---- the browser or the page alone, beside a vault already installed -------

# The daemon's file changes with it, so this is an install with the binary
# that is there.
if [ -n "$site$page" ] && [ -z "$binary" ] && [ -z "$render" ]; then
  [ -x "$BIN" ] || die "the vault is not installed; run with --binary first"
  binary=$BIN
fi
# Once placed, a later install of the binary alone keeps it.
with_site=
if [ -n "$site" ] || { [ -z "$render" ] && [ -d "$SITE_DIR" ]; }; then
  with_site=$SITE_DIR
fi

# The page's address, once given, is kept the same way, read from the
# daemon's own file. The vault refuses a signature made at any other.
if [ -z "$page" ] && [ -z "$render" ] && [ -e "$PLIST" ]; then
  page=$(page_of "$PLIST")
fi
if [ -n "$page" ]; then
  why=$(not_a_page "$page")
  [ -z "$why" ] || die "$why"
fi
page_port=${page##*:}

[ -n "$owner" ] || die "whose vault? run with sudo from the owner's account, or give --owner NAME"
owner_uid=$(id -u "$owner" 2>/dev/null) || die "there is no user $owner"
[ "$owner_uid" != 0 ] || die "the owner cannot be root: approving is what sudo proves, and root needs no sudo"

# The daemon. The socket is launchd's, and the owner's alone: every standard
# account on a Mac has `staff` as its group, so the Linux unit's 0660 to
# the owner's group would let any local account connect (VAULT-DESIGN.md
# §12.2). Owner, the vault's group, 0600, written in decimal (384) because
# a property list has no octal (launchd.plist(5)). The vault group's id is
# filled in by the caller, which knows it. The vault runs under
# `sandbox-exec` and the profile above, which applies it and then execs the
# vault in the same process, so launchd's job is still the vault's pid and
# hands it the socket. A profile that does not apply stops `sandbox-exec`
# before the vault runs, and the vault refuses to serve launchd's socket
# unless the kernel says it is confined, so neither way does it run open.
site_arguments() {
  if [ -n "$with_site" ]; then
    echo "    <string>--site</string><string>$with_site</string>"
    echo "    <string>--site-state</string><string>$HOME_DIR</string>"
  fi
  if [ -n "$page" ]; then
    echo "    <string>--page</string><string>$page</string>"
  fi
}

# With a browser to keep current, or a page to answer, the vault runs from
# boot, with nobody logged in. Without either launchd starts it when it is
# first asked.
site_at_boot() {
  [ -n "$with_site$page" ] || return 0
  echo "  <key>RunAtLoad</key><true/>"
}

daemon_plist() {
  local vault_gid=$1
  cat <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by mecha's scripts/vault/install-macos.sh. -->
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/bin/sandbox-exec</string>
    <string>-p</string>
    <string>$(daemon_profile "$BIN" "/private$HOME_DIR" "/private$VENDORS" "/private$SOCKET" "" "$with_site" "$page_port")</string>
    <string>$BIN</string>
    <string>serve</string>
    <string>--owner-uid</string><string>$owner_uid</string>
    <string>--dir</string><string>$STORE</string>
    <string>--key-file</string><string>$KEY</string>
$(site_arguments)
  </array>
  <key>UserName</key><string>$VAULT_USER</string>
  <key>GroupName</key><string>$VAULT_USER</string>
  <key>Umask</key><integer>63</integer>
$(site_at_boot)
  <key>StandardErrorPath</key><string>$HOME_DIR/serve.log</string>
  <key>Sockets</key>
  <dict>
    <key>Listener</key>
    <dict>
      <key>SockPathName</key><string>$SOCKET</string>
      <key>SockPathOwner</key><integer>$owner_uid</integer>
      <key>SockPathGroup</key><integer>$vault_gid</integer>
      <key>SockPathMode</key><integer>384</integer>
    </dict>
  </dict>
</dict>
</plist>
PLIST
}

sudoers_rule() {
  cat <<RULE
# Written by mecha's scripts/vault/install-macos.sh. Approving a vault entry
# is proof the owner is at the keyboard only if sudo asks every time.
Defaults!$BIN timestamp_timeout=0
RULE
}

write_files() {
  local dir=$1 vault_gid=$2
  daemon_plist "$vault_gid" > "$dir/$LABEL.plist"
  sudoers_rule > "$dir/mecha-vault.sudoers"
}

if [ -n "$render" ]; then
  mkdir -p "$render"
  # A rendering names an id the vault's group would have; the real one is
  # the group's own, read when it is made.
  write_files "$render" "${VAULT_GID_FOR_RENDER:-450}"
  echo "wrote $LABEL.plist and mecha-vault.sudoers to $render"
  exit 0
fi

# ---- everything below changes the machine ---------------------------------

[ "$(id -u)" = 0 ] || die "this needs root: sudo $0 --binary PATH"
[ -n "$binary" ] || die "which binary? --binary target/release/mecha-vault"
[ -f "$binary" ] || die "there is no file $binary; build it first: cargo build --release -p mecha-vault"
for tool in dscl launchctl plutil tmutil visudo install sandbox-exec; do
  command -v "$tool" >/dev/null || die "this needs $tool, and it is not here"
done

"$binary" --help 2>/dev/null | grep -qF -- "$SOCKET" \
  || die "$binary does not look for its socket at $SOCKET; it is not the vault this script installs"
if [ -n "$page" ]; then
  "$binary" serve --help 2>/dev/null | grep -qF -- "--page" \
    || die "$binary has no page; build it from the same source as this script"
fi
if [ -n "$with_site" ]; then
  "$binary" serve --help 2>/dev/null | grep -qF -- "--site-state" \
    || die "$binary keeps no browser for signed-in sites, and this install has one; build a newer vault"
fi
"$binary" serve --help 2>/dev/null | grep -qF -- "$VENDORS" \
  || die "$binary does not read definitions from $VENDORS; it is not the vault this script installs"

# The key is a plain file only FileVault keeps from a copied disk
# (VAULT-DESIGN.md §12.2; the owner's ruling, 2026-12-17): no install
# without it, unless the owner says by flag that they take that risk.
filevault=$(/usr/bin/fdesetup status 2>&1) || filevault="unreadable: $filevault"
why=$(filevault_refusal "$filevault" "$allow_no_filevault")
[ -z "$why" ] || die "$why"
case "$filevault" in
  "FileVault is On"*) ;;
  *) echo "warning: FileVault is not on ($filevault); the vault's key can be read from a copied disk" >&2 ;;
esac

# A clean Mac may lack `/usr/local/bin`, or `/usr/local` itself: whatever
# installs there first makes it. Made here, root's, every missing level,
# only under the nearest directory that is there and root's alone; the walk
# below then checks it with the rest.
if [ ! -e "$(dirname "$BIN")" ]; then
  there=$(dirname "$BIN")
  while [ ! -e "$there" ]; do there=$(dirname "$there"); done
  why=$(not_roots_alone_to_the_top "$there")
  [ -z "$why" ] || die "$why; $(dirname "$BIN") would not be root's alone"
  install -d -o root -g wheel -m 0755 "$(dirname "$BIN")"
  echo "made $(dirname "$BIN")"
fi
for guarded in "$(dirname "$BIN")" "$(dirname "$PLIST")" "$(dirname "$VENDORS")"; do
  why=$(not_roots_alone_to_the_top "$guarded")
  if [ -n "$why" ] && [ "$guarded" = "$(dirname "$BIN")" ]; then
    # Intel Homebrew hands /usr/local to the console user.
    die "$why; a binary there could be replaced by that user. Make it root's (sudo chown -R root:wheel $guarded, after checking what else lives there) or install elsewhere"
  fi
  [ -z "$why" ] || die "$why; what the vault runs from would not be root's alone"
done
# Where the key and the entries go: a directory above it that someone else
# can write is one where the key could be swapped for one they also hold.
why=$(not_roots_alone_to_the_top "$(dirname "$HOME_DIR")")
[ -z "$why" ] || die "$why; the vault's key would not be the vault's alone"
if [ -e "$VENDORS" ]; then
  why=$(not_roots_alone_to_the_top "$VENDORS")
  [ -z "$why" ] || die "$why; the definitions would not be root's alone"
fi

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT

if ! dscl . -read "/Users/$VAULT_USER" >/dev/null 2>&1; then
  id=$(free_system_id)
  [ -n "$id" ] || die "no free system id between 400 and 499 for $VAULT_USER"
  dscl . -create "/Groups/$VAULT_USER" PrimaryGroupID "$id"
  dscl . -create "/Users/$VAULT_USER" UniqueID "$id"
  dscl . -create "/Users/$VAULT_USER" PrimaryGroupID "$id"
  dscl . -create "/Users/$VAULT_USER" UserShell /usr/bin/false
  dscl . -create "/Users/$VAULT_USER" NFSHomeDirectory "$HOME_DIR"
  dscl . -create "/Users/$VAULT_USER" RealName "mecha vault"
  dscl . -create "/Users/$VAULT_USER" Password '*'
  dscl . -create "/Users/$VAULT_USER" IsHidden 1
  # So that `id` below reads the new account, not a cached miss.
  dscacheutil -flushcache
  echo "made the user $VAULT_USER (id $id)"
fi
vault_uid=$(id -u "$VAULT_USER")
vault_gid=$(id -g "$VAULT_USER")
# One range, the one the id is picked from: an account already there is
# kept only inside it.
{ [ "$vault_uid" -ge 400 ] && [ "$vault_uid" -le 499 ]; } \
  || die "$VAULT_USER has id $vault_uid, which is not between 400 and 499, where the vault's account is made"

write_files "$staging" "$vault_gid"
plutil -lint "$staging/$LABEL.plist" >/dev/null || die "the daemon's file does not parse; nothing more was changed"
chmod 0440 "$staging/mecha-vault.sudoers"
visudo -cf "$staging/mecha-vault.sudoers" >/dev/null \
  || die "sudo does not accept the rule this would write; nothing more was changed"

install -d -o "$VAULT_USER" -g "$VAULT_USER" -m 0700 "$HOME_DIR"
# Asked as `not_roots_alone` asks, of the vault's user in root's place.
why=$(not_roots_alone "$HOME_DIR" "$vault_uid")
[ -z "$why" ] || die "$(printf '%s' "$why" | sed "s/root's/the vault's/g"); the vault's home is not the vault's alone"
[ "$(stat -f %Lp "$HOME_DIR")" = 700 ] || die "$HOME_DIR is not 0700"
# The key is made once. A second would leave every stored secret sealed
# under a key that is gone. Made before the binary goes in.
why=$(not_a_plain_key "$KEY")
[ -z "$why" ] || die "$why"
if [ -e "$KEY" ]; then
  echo "kept the vault's key at $KEY"
else
  # Made in root's own staging directory, never by a redirect into the
  # vault user's home, where a link planted at the new name would be
  # written through; `mv -h` then replaces the name and follows nothing.
  (
    umask 077
    head -c 32 /dev/urandom > "$staging/vault.key"
  )
  chown "$VAULT_USER:$VAULT_USER" "$staging/vault.key"
  mv -fh "$staging/vault.key" "$KEY"
  echo "made the vault's key at $KEY"
fi
# Every run, so a key restored or moved is held as V21 says, and the
# service, which refuses a key that is not, can start. `-h` throughout,
# and the check again: a link put there since the one above is changed
# itself, not what it names, and is then refused here and by the start.
chown -h "$VAULT_USER:$VAULT_USER" "$KEY"
chmod -h 0600 "$KEY"
# The mode is not the whole answer on a Mac: an access list reads past it,
# and the vault refuses a key that carries one. None is meant; none is kept.
chmod -h -N "$KEY"
why=$(not_a_plain_key "$KEY")
[ -z "$why" ] || die "$why"
tmutil addexclusion "$KEY" \
  || die "tmutil could not exclude $KEY from Time Machine; the key is in place and the binary is not installed"
[ "$(tmutil isexcluded "$KEY" | awk '{print $1}')" = "[Excluded]" ] \
  || die "$KEY is not excluded from Time Machine after tmutil addexclusion"

# The new binary runs under the daemon's profile before it replaces the
# old: a vault that serves launchd's socket only confined, behind a profile
# that does not apply, would refuse every start. Rendered for the new
# binary's own path, since the profile names what it may run by path.
binary_at=$(cd "$(dirname "$binary")" && pwd -P)/$(basename "$binary")
sandbox-exec -p "$(daemon_profile "$binary_at" "/private$HOME_DIR" "/private$VENDORS" "/private$SOCKET" "" "$with_site" "$page_port")" "$binary_at" --help >/dev/null \
  || die "$binary does not run under the vault's Seatbelt profile; the installed binary and the daemon are not changed"

install -o root -g wheel -m 0755 "$binary" "$BIN.new"
mv -f "$BIN.new" "$BIN"
echo "installed $BIN"
if [ -n "$relay" ]; then
  place_relay "$relay"
fi
if [ -n "$site" ]; then
  place_site "$site"
fi

install -d -o root -g wheel -m 0755 "$VENDORS"

# The profile the daemon will run under parses and lets the installed
# binary run, asked before launchd is given it: a profile that does not
# apply would leave a daemon launchd starts and stops again forever.
sandbox-exec -p "$(daemon_profile "$BIN" "/private$HOME_DIR" "/private$VENDORS" "/private$SOCKET" "" "$with_site" "$page_port")" "$BIN" --help >/dev/null \
  || die "the vault does not run under its Seatbelt profile; the binary is installed and the daemon is not changed"

# A daemon whose file changed is loaded again, or launchd goes on with the
# old socket and arguments.
loaded=no
launchctl print "system/$LABEL" >/dev/null 2>&1 && loaded=yes
changed=yes
if [ -e "$PLIST" ] && cmp -s "$staging/$LABEL.plist" "$PLIST"; then
  changed=no
fi
install -o root -g wheel -m 0644 "$staging/$LABEL.plist" "$PLIST"
install -o root -g wheel -m 0440 "$staging/mecha-vault.sudoers" "$SUDOERS"

if [ "$loaded" = yes ] && [ "$changed" = yes ]; then
  launchctl bootout "system/$LABEL" 2>/dev/null || true
  # bootout can return before the job has left the domain, and a bootstrap
  # then fails; wait for it to go, up to ten seconds.
  for _ in $(seq 50); do
    launchctl print "system/$LABEL" >/dev/null 2>&1 || break
    sleep 0.2
  done
  launchctl print "system/$LABEL" >/dev/null 2>&1 \
    && die "the old daemon did not leave launchd; see: launchctl print system/$LABEL"
  # The old socket's name stays behind with nothing listening; gone, the
  # wait below waits for launchd's new one rather than finding the old.
  rm -f "$SOCKET"
  loaded=no
  echo "the daemon's file changed; it is loaded again"
fi
if [ "$loaded" = no ]; then
  launchctl bootstrap system "$PLIST" || die "launchd did not load $PLIST"
else
  # A service already running holds the old binary.
  launchctl kill TERM "system/$LABEL" 2>/dev/null || true
fi

# ---- ask the installed thing, not the files --------------------------------

# launchd makes the socket a moment after the bootstrap returns: wait for it,
# up to ten seconds, rather than asking a path that is not there yet.
for _ in $(seq 50); do
  [ -S "$SOCKET" ] && break
  sleep 0.2
done
[ -S "$SOCKET" ] || die "launchd made no socket at $SOCKET; see: launchctl print system/$LABEL"

as_owner() {
  # sudo from root to the owner records nothing for the owner's own sudo.
  sudo -u "$owner" -- "$@"
}

# The first answer is asked for a few seconds: launchd starts the vault on
# the first connect, and a daemon just loaded may still be coming up.
answered=no
for _ in $(seq 20); do
  if as_owner "$BIN" list >/dev/null 2>"$staging/list.err"; then
    answered=yes
    break
  fi
  sleep 0.5
done
if [ "$answered" = yes ]; then
  echo "the vault answers $owner at $SOCKET"
  # It serves launchd's socket only where the kernel says it is confined.
  echo "it runs under its Seatbelt profile (the vault answers launchd's socket only confined)"
else
  cat "$staging/list.err" >&2
  echo "the vault's own words, from $HOME_DIR/serve.log:" >&2
  tail -n 5 "$HOME_DIR/serve.log" >&2 2>/dev/null || true
  die "installed, and the vault does not answer $owner; see: launchctl print system/$LABEL, and sudo tail $HOME_DIR/serve.log"
fi

# The vault tries its browser at every start. Asked for up to a minute: the
# try takes about ten seconds, and longer on a busy Mac.
if [ -n "$with_site" ]; then
  says=
  for _ in $(seq 60); do
    says=$(as_owner "$BIN" browser 2>/dev/null) || true
    case "$says" in *"it starts."*|*"does not start."*) break ;; esac
    sleep 1
  done
  case "$says" in
    *"it starts."*) echo "the vault's browser: $(printf '%s' "$says" | head -n 1)" ;;
    *) die "installed, and the vault's browser does not start: $says See: sudo tail $HOME_DIR/serve.log" ;;
  esac
fi

# The page, asked as a browser would: the name is the address's own.
if [ -n "$page" ]; then
  said=
  for _ in $(seq 20); do
    said=$(curl -s -o /dev/null -w '%{http_code}' -H "Host: ${page#https://}" "http://127.0.0.1:$page_port/") || true
    [ "$said" = 200 ] && break
    sleep 0.5
  done
  [ "$said" = 200 ] || die "installed, and the vault's page does not answer on port $page_port; see: sudo tail $HOME_DIR/serve.log"
  echo "the vault's page answers on this machine's port $page_port"
  echo "to reach it at $page, as $owner:"
  echo "    tailscale serve --bg --https=$page_port http://127.0.0.1:$page_port"
  echo "then, to set up a first device: sudo mecha-vault passkey invite"
fi

# The socket is the owner's alone: another account is refused at connect,
# before the service hears it. `nobody` is asked, as the account nearest a
# second user that every Mac has.
if sudo -u nobody "$BIN" list >/dev/null 2>"$staging/nobody.err"; then
  die "the vault answered nobody; the socket at $SOCKET is open to other accounts"
fi
grep -qi 'permission denied' "$staging/nobody.err" \
  || die "nobody's connect failed, and not as a refused connect: $(cat "$staging/nobody.err")"
echo "another account is refused at the socket (measured as nobody)"

verdict=unmeasured
said=
if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" = "$owner" ]; then
  if as_owner sudo -n true 2>/dev/null; then
    status=0
    said=$(as_owner env LC_ALL=C sudo -n "$BIN" list 2>&1 >/dev/null) || status=$?
    verdict=$(sudo_verdict "$status" "$said")
  fi
fi
case "$verdict" in
  yes)
    echo "sudo asks for the password every time for mecha-vault (measured: a remembered password passed \`true\` and not \`mecha-vault\`)"
    ;;
  no)
    echo >&2
    echo "WARNING: sudo ran mecha-vault for $owner with NO password." >&2
    echo "Either $owner has a NOPASSWD rule, or this sudo does not honour the rule in $SUDOERS." >&2
    echo "Until that is fixed, \`sudo mecha-vault approve\` proves nothing: any process of $owner's can approve an entry." >&2
    exit 2
    ;;
  *)
    if [ "$verdict" = unknown ]; then
      echo "sudo would not run mecha-vault for $owner, and not for want of a password. It said:"
      echo "    $said"
      echo "That is not a measurement, and \`sudo mecha-vault approve\` may not run at all."
    fi
    echo "Whether sudo asks every time could not be measured from here. Check it by hand, on one terminal:"
    echo "    sudo true && sudo mecha-vault list"
    echo "The second command must ask for the password again. If it does not, \`sudo mecha-vault approve\` proves nothing."
    ;;
esac

echo
echo "Next, as $owner:"
echo "    mecha-vault add <vendor>/api_token --origin https://… --use 'GET /…' --as bearer"
echo "    sudo mecha-vault approve <vendor>/api_token"
