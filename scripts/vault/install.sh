#!/usr/bin/env bash
# Installs the vault's service, or updates its binary (docs/VAULT-DESIGN.md
# §3, V13). Linux with systemd.
#
#   cargo build --release -p mecha-vault
#   sudo scripts/vault/install.sh --binary target/release/mecha-vault
#
# Run it again the same way after a rebuild: it replaces the binary and
# restarts the service, and it never makes a second key.
#
# What it leaves on the machine:
#
#   a system user `mecha-vault`, with no shell and no home
#   /usr/local/bin/mecha-vault                root's, so no process of the
#                                             owner's can replace what holds
#                                             the secrets
#   /usr/local/bin/mecha-vault-relay          with --relay: what mecha starts
#                                             to reach the socket; it holds
#                                             no secret, and is root's so the
#                                             name mecha trusts is one file
#   /etc/mecha-vault/vault.key.cred           the vault's key, encrypted to
#                                             this machine (systemd-creds)
#   /etc/mecha-vault-vendors/                 the vendors' definitions: what is
#                                             fetched with a token, as files
#                                             only root can write
#   /etc/systemd/system/mecha-vault.socket    the socket, made by systemd for
#                                             the owner's group
#   /etc/systemd/system/mecha-vault.service   the service, as its own user
#   with --site, what a signed-in site's browser runs in
#   (docs/SITE-SESSIONS-DESIGN.md §3.3):
#     a system user `mecha-site`, which is not the vault's
#     /usr/local/bin/mecha-vault-site
#     /etc/mecha-vault-site/               the policy Chrome runs under there
#     /etc/systemd/system/mecha-vault-site.socket and mecha-vault-site@.service
#     the same two for the window the owner signs in to by hand, named
#     mecha-vault-site-window, with /etc/mecha-vault-site-window/ and
#     /usr/local/lib/mecha-vault-window/; that window needs the package xvfb
#     /var/lib/mecha-vault-site/           the sites' profiles, that user's alone
#   /etc/sudoers.d/mecha-vault                sudo asks for the password every
#                                             time for this one command
#   /var/lib/mecha-vault/                     the entries, the vault user's alone
#
# To see the files it would write, as any user and changing nothing:
#
#   scripts/vault/install.sh --render DIR --owner NAME
#
# To put a vendor's definition in place, once the vault is installed. The
# file is named for its vendor, as acme-cloud.json:
#
#   sudo scripts/vault/install.sh --vendor FILE
#
# To put in place the small program mecha starts to reach the vault
# (`mecha features enable invoices` then finds it), with --binary or alone
# once the vault is installed:
#
#   sudo scripts/vault/install.sh --relay target/release/mecha-vault-relay
#
# To put in place what runs a signed-in site's browser, with --binary or
# alone once the vault is installed. Chrome itself is the system's, and is
# not installed here:
#
#   sudo scripts/vault/install.sh --site target/release/mecha-vault-site
#
# To give the vault its own page, at an address of its own (a port no other
# page has, since the port is what keeps other pages' scripts out of it):
#
#   sudo scripts/vault/install.sh --page https://NAME.TAILNET.ts.net:8445
#
# This script asks for nothing secret and reads none. The key is made here
# from the system's random bytes and goes straight into systemd-creds.
set -euo pipefail

VAULT_USER=mecha-vault
BIN=/usr/local/bin/mecha-vault
RELAY_BIN=/usr/local/bin/mecha-vault-relay
# The one path every client looks at. It is compiled into the binary too,
# and the unit and the binary are compared below.
SOCKET=/run/mecha-vault/vault.sock
CRED_DIR=/etc/mecha-vault
CRED=$CRED_DIR/vault.key.cred
# Apart from the key's directory, which is closed to everyone but root:
# the service reads this one as its own user. Compiled into the binary
# too, and compared below.
VENDORS=/etc/mecha-vault-vendors
UNITS=/etc/systemd/system
SITE_USER=mecha-site
SITE_BIN=/usr/local/bin/mecha-vault-site
# Compiled into the vault too, and compared by a test.
SITE_SOCKET=/run/mecha-vault-site/site.sock
SITE_POLICY=/etc/mecha-vault-site
WINDOW_SOCKET=/run/mecha-vault-site/window.sock
WINDOW_POLICY=/etc/mecha-vault-site-window
WINDOW_FILES=/usr/local/lib/mecha-vault-window
SUDOERS=/etc/sudoers.d/mecha-vault

die() {
  echo "install.sh: $*" >&2
  exit 1
}

# What `sudo -n <the vault's command>` showed, given its exit status and
# what it said, after a remembered password had passed `sudo -n true`.
#   no       it ran with no password
#   yes      it wanted a password, and said so
#   unknown  it failed for another reason, which is not a measurement:
#            a sudo that will not run the command at all exits the same
#            way as one that asks, and only its words tell them apart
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

# Why a directory is not root's alone, or nothing when it is. An access
# list entry that grants writing shows in the mode's group bits, through
# the list's mask, and is caught there. The list is asked for by name as
# well and any entry at all is refused: one the mask holds back today is
# one `chmod g+w` away from working, and a default entry is handed to
# every file made in the directory.
# The second argument is whose the directory should be; a test that is
# not root gives its own user, and the script gives none.
not_roots_alone() {
  local dir=$1 whose=${2:-0}
  [ -d "$dir" ] || { echo "there is no $dir"; return; }
  [ "$(stat -c %u "$dir")" = "$whose" ] || { echo "$dir is not root's"; return; }
  case "$(stat -c %A "$dir")" in
    ?????w????|????????w?) echo "$dir can be written by others than root"; return ;;
  esac
  if command -v getfacl >/dev/null; then
    # A list that could not be read is not a list that is empty.
    local lists
    if ! lists=$(getfacl --omit-header --skip-base --absolute-names "$dir" 2>&1); then
      echo "the access lists on $dir could not be read: $lists"
    elif [ -n "$lists" ]; then
      echo "$dir has an access list beyond its mode; see: getfacl $dir"
    fi
  fi
}

# The same, for a directory and every directory above it: whoever can
# write one of those can move the one below aside and put their own in
# its place.
not_roots_alone_to_the_top() {
  local dir=$1 why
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
# Why a file is not the relay this script installs, or nothing when it
# is. It is asked, not trusted from its name, and asked two things. The
# socket it forwards to has to be the one the unit binds. And it has to
# answer as the relay does: the vault's own binary names the same socket
# in its help, so the help alone cannot tell the two apart, and what
# only the relay does is offer its one tool to whatever starts it.
not_the_relay() {
  local relay=$1
  "$relay" --help 2>/dev/null | grep -qF -- "$SOCKET" \
    || { echo "$relay does not look for the vault at $SOCKET"; return; }
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' \
    | "$relay" 2>/dev/null | grep -qF -- '"invoice_fetch"' \
    || echo "$relay does not offer invoice_fetch when it is started"
}

# Puts the relay in place.
place_relay() {
  local relay=$1 why
  [ -f "$relay" ] || die "there is no file $relay; build it first: cargo build --release -p mecha-vault"
  why=$(not_the_relay "$relay")
  [ -z "$why" ] || die "$why; it is not the relay this script installs"
  why=$(not_roots_alone_to_the_top "$(dirname "$RELAY_BIN")")
  [ -z "$why" ] || die "$why; the relay there would not be root's alone"
  install -o root -g root -m 0755 "$relay" "$RELAY_BIN.new"
  mv -f "$RELAY_BIN.new" "$RELAY_BIN"
  echo "installed $RELAY_BIN"
}

# Only the vault's user can open it, and each connection it opens is one
# browser. Eight is more sites than are read at once.
# Given the path to listen at.
site_socket_unit() {
  cat <<UNIT
[Unit]
Description=mecha vault: a signed-in site's browser (socket)

[Socket]
ListenStream=$1
SocketUser=$VAULT_USER
SocketGroup=$VAULT_USER
SocketMode=0600
DirectoryMode=0755
RemoveOnStop=yes
Accept=yes
MaxConnections=8

[Install]
WantedBy=sockets.target
UNIT
}

# The vault's unit, less the two lines Chrome cannot run under
# (RestrictNamespaces= and MemoryDenyWriteExecute=), less the network, and
# as a user who can read nothing of the vault's. Its profiles are its own.
# Each build of Chrome reads managed policy from a place of its own,
# and the unit lays mecha's over all of them, for itself and nobody else.
# RuntimeMaxSec= ends one whose connection was somehow never closed.
# Given the folder its policy is in: the usual one, or a sign-in window's.
site_service_unit() {
  cat <<UNIT
[Unit]
Description=mecha vault: a signed-in site's browser
CollectMode=inactive-or-failed

[Service]
Type=simple
User=$SITE_USER
Group=$SITE_USER
ExecStart=$SITE_BIN
StandardInput=socket
StandardOutput=socket
StandardError=journal
StateDirectory=mecha-vault-site
StateDirectoryMode=0700
UMask=0077
RuntimeMaxSec=2h
TimeoutStopSec=10
KillMode=control-group

PrivateNetwork=yes
InaccessiblePaths=-/var/lib/mecha-vault -/etc/mecha-vault -/run/mecha-vault
TemporaryFileSystem=/etc/opt:ro /etc/chromium:ro /etc/chromium-browser:ro
BindReadOnlyPaths=$1:/etc/opt/chrome/policies/managed
BindReadOnlyPaths=$1:/etc/opt/chrome_for_testing/policies/managed
BindReadOnlyPaths=$1:/etc/chromium/policies/managed
BindReadOnlyPaths=$1:/etc/chromium-browser/policies/managed

NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
SystemCallArchitectures=native
UNIT
}

# Both pairs of units, into a directory.
site_units() {
  site_socket_unit "$SITE_SOCKET" > "$1/mecha-vault-site.socket"
  site_service_unit "$SITE_POLICY" > "$1/mecha-vault-site@.service"
  site_socket_unit "$WINDOW_SOCKET" > "$1/mecha-vault-site-window.socket"
  site_service_unit "$WINDOW_POLICY" > "$1/mecha-vault-site-window@.service"
}

# Everything a site's browser runs in. The vault is asked for the policy
# and not a copy in this script, so there is one.
place_site() {
  local program=$1 why
  [ -f "$program" ] || die "there is no file $program; build it first: cargo build --release -p mecha-vault"
  why=$(not_roots_alone_to_the_top "$(dirname "$SITE_BIN")")
  [ -z "$why" ] || die "$why; what a site's browser runs from would not be root's alone"
  if ! id -u "$SITE_USER" >/dev/null 2>&1; then
    useradd --system --user-group --no-create-home --home-dir /nonexistent \
      --shell /usr/sbin/nologin "$SITE_USER"
    echo "made the user $SITE_USER"
  fi
  # Who can put another file here chooses what the browser holding a
  # session may do. A folder is asked about once made, for a list its
  # parent hands down.
  local folder name made
  for folder in "$SITE_POLICY" "$WINDOW_POLICY" "$WINDOW_FILES"; do
    install -d -o root -g root -m 0755 "$folder"
    why=$(not_roots_alone_to_the_top "$folder")
    [ -z "$why" ] || die "$why; the policy a site's browser runs under would not be root's alone"
  done
  "$BIN" browser-policy > "$SITE_POLICY/.mecha.json.new" \
    || die "$BIN does not give the browser's policy; install the vault built beside $program first"
  chmod 0644 "$SITE_POLICY/.mecha.json.new"
  mv -f "$SITE_POLICY/.mecha.json.new" "$SITE_POLICY/mecha.json"
  made=$(mktemp -d)
  "$BIN" window-files "$made" \
    || die "$BIN does not give what a sign-in window needs; install the vault built beside $program first"
  for name in own-pages.crx update.xml; do
    install -o root -g root -m 0644 "$made/$name" "$WINDOW_FILES/$name"
  done
  install -o root -g root -m 0644 "$made/policy.json" "$WINDOW_POLICY/mecha.json"
  rm -f "$made/own-pages.crx" "$made/update.xml" "$made/policy.json"
  rmdir "$made"
  install -o root -g root -m 0755 "$program" "$SITE_BIN.new"
  mv -f "$SITE_BIN.new" "$SITE_BIN"
  site_units "$UNITS"
  chmod 0644 "$UNITS"/mecha-vault-site{,-window}.socket "$UNITS"/mecha-vault-site{,-window}@.service
  systemctl daemon-reload
  for name in mecha-vault-site mecha-vault-site-window; do
    systemctl enable "$name.socket" >/dev/null 2>&1 \
      && systemctl restart "$name.socket" \
      || die "the site browser's socket did not start; see: systemctl status $name.socket"
  done
  echo "installed $SITE_BIN, listening for the vault at $SITE_SOCKET and $WINDOW_SOCKET"
  [ -x /usr/bin/Xvfb ] \
    || echo "signing in to a site by hand in a window needs one more package: apt install xvfb"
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

# The page's address in a service's unit, or nothing.
page_of() {
  sed -n 's#^ExecStart=.* --page \([^ ]*\)$#\1#p' "$1"
}

# Sourced, this file gives its functions and does nothing: that is how
# the two above are tested. Run, it goes on.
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
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary=${2:?--binary needs a path}; shift 2 ;;
    --owner)  owner=${2:?--owner needs a user name}; shift 2 ;;
    --render) render=${2:?--render needs a directory}; shift 2 ;;
    --vendor) vendor=${2:?--vendor needs a file}; shift 2 ;;
    --relay)  relay=${2:?--relay needs a path}; shift 2 ;;
    --site)   site=${2:?--site needs a path}; shift 2 ;;
    --page)   page=${2:?--page needs an address}; shift 2 ;;
    -h|--help) sed -n '2,67p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

# --render writes the files for reading and places nothing, so a relay
# named beside it would be left out with nothing said.
if [ -n "$render" ] && [ -n "$relay$site" ]; then
  die "--render places nothing, so --relay or --site beside it would be dropped; give them apart"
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
  # Copied once, into a directory of root's own, and it is the copy that
  # is checked and moved in: a file read twice could be one thing when
  # it was checked and another when it was placed. The copy keeps the
  # file's name, which the check reads the vendor from.
  name=$(basename "$vendor")
  staged=$(mktemp -d)
  trap 'rm -rf "$staged"' EXIT
  install -o root -g root -m 0644 "$vendor" "$staged/$name"
  # The installed vault says whether it would read this file, so a file
  # it would refuse is never put where it looks.
  "$BIN" vendors --check "$staged/$name" || die "nothing was changed"
  # Moved in under a name the vault skips, then renamed: it never reads
  # half a file.
  install -o root -g root -m 0644 "$staged/$name" "$VENDORS/.$name.new"
  mv -f "$VENDORS/.$name.new" "$VENDORS/$name"
  echo "placed $VENDORS/$name"
  echo "an entry for this vendor is approved against this file: one approved before now needs approving again"
  exit 0
fi

# ---- the page, beside a vault already installed ----------------------------

# The service's unit changes with it, so this is an install with the binary
# that is there. The address, once given, is kept by a later install.
if [ -n "$page" ] && [ -z "$binary" ] && [ -z "$render" ]; then
  [ -x "$BIN" ] || die "the vault is not installed; run with --binary first"
  binary=$BIN
fi
if [ -z "$page" ] && [ -z "$render" ] && [ -e "$UNITS/mecha-vault.service" ]; then
  page=$(page_of "$UNITS/mecha-vault.service")
fi
if [ -n "$page" ]; then
  why=$(not_a_page "$page")
  [ -z "$why" ] || die "$why"
fi
page_port=${page##*:}

# ---- the relay alone, beside a vault already installed ---------------------

if [ -n "$relay" ] && [ -z "$binary" ]; then
  [ "$(id -u)" = 0 ] || die "this needs root: sudo $0 --relay $relay"
  [ -x "$BIN" ] || die "the vault is not installed; run with --binary first"
  place_relay "$relay"
  [ -z "$site" ] || place_site "$site"
  exit 0
fi

# ---- what runs a site's browser, beside a vault already installed ----------

if [ -n "$site" ] && [ -z "$binary" ]; then
  [ "$(id -u)" = 0 ] || die "this needs root: sudo $0 --site $site"
  [ -x "$BIN" ] || die "the vault is not installed; run with --binary first"
  place_site "$site"
  exit 0
fi

[ -n "$owner" ] || die "whose vault? run with sudo from the owner's account, or give --owner NAME"
owner_uid=$(id -u "$owner" 2>/dev/null) || die "there is no user $owner"
owner_group=$(id -gn "$owner")
# Approval is `sudo mecha-vault approve`: the service approves only for
# user 0. An owner who is user 0 passes that with no password, so the
# approval would prove nothing, and the service refuses to start for one.
[ "$owner_uid" != 0 ] || die "the owner cannot be root: approving is what sudo proves, and root needs no sudo"
case "$owner" in
  *[!A-Za-z0-9._-]*) die "the owner's name has characters a unit file cannot carry: $owner" ;;
esac
case "$owner_group" in
  *[!A-Za-z0-9._-]*) die "the owner's group has characters a unit file cannot carry: $owner_group" ;;
esac

# The socket is for the vault's user and the owner's group. Who is
# answered is decided by the service from the kernel's word on the caller
# (owner or root), so on a machine where that group has other members
# they reach the socket and are refused at it.
socket_unit() {
  cat <<UNIT
[Unit]
Description=mecha vault (socket)

[Socket]
ListenStream=$SOCKET
SocketUser=$VAULT_USER
SocketGroup=$owner_group
SocketMode=0660
DirectoryMode=0755
RemoveOnStop=yes

[Install]
WantedBy=sockets.target
UNIT
}

# No RuntimeDirectory= here: /run/mecha-vault is the socket unit's, and a
# runtime directory of the service's would be removed, socket and all,
# each time the service stopped. [Install] only with a page, which has to
# answer from boot: without one the socket is what is enabled, and the
# service is started by it. AF_NETLINK is for the
# resolver, which asks the kernel which address families the machine has.
service_unit() {
  cat <<UNIT
[Unit]
Description=mecha vault
Requires=mecha-vault.socket
After=mecha-vault.socket

[Service]
Type=simple
User=$VAULT_USER
Group=$VAULT_USER
ExecStart=$BIN serve --owner-uid $owner_uid${page:+ --page $page}
StateDirectory=mecha-vault
StateDirectoryMode=0700
LoadCredentialEncrypted=vault.key:$CRED
UMask=0077
Restart=on-failure
RestartSec=2

NoNewPrivileges=yes
CapabilityBoundingSet=
AmbientCapabilities=
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
RestrictNamespaces=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
UNIT
  if [ -n "$page" ]; then
    printf '\n[Install]\nWantedBy=multi-user.target\n'
  fi
}

# sudo remembers a password for some minutes on a terminal, and inside
# that window a tool call from the same session would pass `approve` with
# none. For this one command the memory is nothing. Whether sudo honours
# it is measured at the end of an install, not assumed.
sudoers_rule() {
  cat <<RULE
# Written by mecha's scripts/vault/install.sh. Approving a vault entry is
# proof the owner is at the keyboard only if sudo asks every time.
Defaults!$BIN timestamp_timeout=0
RULE
}

write_files() {
  local dir=$1
  site_units "$dir"
  socket_unit > "$dir/mecha-vault.socket"
  service_unit > "$dir/mecha-vault.service"
  sudoers_rule > "$dir/mecha-vault.sudoers"
}

if [ -n "$render" ]; then
  mkdir -p "$render"
  write_files "$render"
  echo "wrote mecha-vault.socket, mecha-vault.service, mecha-vault.sudoers, and a socket and a service for each of mecha-vault-site and mecha-vault-site-window to $render"
  exit 0
fi

# ---- everything below changes the machine ---------------------------------

[ "$(id -u)" = 0 ] || die "this needs root: sudo $0 --binary PATH"
[ -n "$binary" ] || die "which binary? --binary target/release/mecha-vault"
[ -f "$binary" ] || die "there is no file $binary; build it first: cargo build --release -p mecha-vault"
for tool in systemctl systemd-creds useradd visudo install; do
  command -v "$tool" >/dev/null || die "this needs $tool, and it is not here"
done

# The binary is asked what it is, not trusted from its name: the socket
# path the unit listens at has to be the one it was built with.
"$binary" --help 2>/dev/null | grep -qF -- "$SOCKET" \
  || die "$binary does not look for its socket at $SOCKET; it is not the vault this script installs"
"$binary" serve --help 2>/dev/null | grep -qF -- "$VENDORS" \
  || die "$binary does not read definitions from $VENDORS; it is not the vault this script installs"

if [ -n "$page" ]; then
  "$binary" serve --help 2>/dev/null | grep -qF -- "--page" \
    || die "$binary has no page; build it from the same source as this script"
fi

# Where the binary goes must be root's alone, or replacing the binary is
# how a process of the owner's reads every secret. The same holds for
# where the unit goes, which names the binary to start, and for where
# the key is, which could be swapped for one somebody else also holds.
# And for where the definitions are, which say what an approved token
# is used for. The key's directory and the definitions' are checked when
# they are there, which is every run after the first; the first makes
# them.
for guarded in "$(dirname "$BIN")" "$UNITS" "$CRED_DIR" "$VENDORS"; do
  if [ ! -e "$guarded" ] && { [ "$guarded" = "$CRED_DIR" ] || [ "$guarded" = "$VENDORS" ]; }; then
    guarded=$(dirname "$guarded")
  fi
  why=$(not_roots_alone_to_the_top "$guarded")
  [ -z "$why" ] || die "$why; what the vault runs from would not be root's alone"
done
command -v getfacl >/dev/null \
  || echo "note: getfacl is not here, so access lists on $(dirname "$BIN") were not checked; only its mode was"

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
write_files "$staging"
chmod 0440 "$staging/mecha-vault.sudoers"
visudo -cf "$staging/mecha-vault.sudoers" >/dev/null \
  || die "sudo does not accept the rule this would write; nothing was changed"

if ! id -u "$VAULT_USER" >/dev/null 2>&1; then
  useradd --system --user-group --no-create-home --home-dir /nonexistent \
    --shell /usr/sbin/nologin "$VAULT_USER"
  echo "made the user $VAULT_USER"
fi

# The key is made once. A second one would leave every stored secret
# sealed under a key that is gone. It is made before the binary goes in,
# so a machine that cannot make one is left with a user and nothing else.
if [ -e "$CRED" ]; then
  echo "kept the vault's key at $CRED"
else
  install -d -o root -g root -m 0700 "$CRED_DIR"
  (
    umask 077
    head -c 32 /dev/urandom | systemd-creds encrypt --name=vault.key - "$CRED.new"
  )
  mv "$CRED.new" "$CRED"
  echo "made the vault's key, encrypted to this machine, at $CRED"
fi

install -o root -g root -m 0755 "$binary" "$BIN.new"
mv -f "$BIN.new" "$BIN"
echo "installed $BIN"
if [ -n "$relay" ]; then
  place_relay "$relay"
fi
if [ -n "$site" ]; then
  place_site "$site"
fi

# Root's to write and anyone's to read: the service reads it as its own
# user, and what it says is no secret from the owner.
install -d -o root -g root -m 0755 "$VENDORS"

# Who may reach a socket is set when it is bound. A socket unit that
# changed (another owner, another group) has to be bound again, or the
# new file sits on disk while the old socket goes on listening.
socket_changed=no
if [ -e "$UNITS/mecha-vault.socket" ] \
  && ! cmp -s "$staging/mecha-vault.socket" "$UNITS/mecha-vault.socket"; then
  socket_changed=yes
fi

install -o root -g root -m 0644 "$staging/mecha-vault.socket" "$UNITS/mecha-vault.socket"
install -o root -g root -m 0644 "$staging/mecha-vault.service" "$UNITS/mecha-vault.service"
install -o root -g root -m 0440 "$staging/mecha-vault.sudoers" "$SUDOERS"

systemctl daemon-reload
if [ "$socket_changed" = yes ]; then
  # The service goes with it: stopping the socket removes its file, and
  # a service left holding the old one would listen at a name that is
  # gone.
  systemctl stop mecha-vault.service mecha-vault.socket
  echo "the socket's unit changed; it is bound again"
fi
systemctl enable --now mecha-vault.socket >/dev/null \
  || die "the socket did not start; see: systemctl status mecha-vault.socket"
# A service already running holds the old binary. One that is not is
# started by its first caller.
systemctl try-restart mecha-vault.service \
  || die "the service did not restart; see: journalctl -u mecha-vault.service"

if [ -n "$page" ]; then
  systemctl enable --now mecha-vault.service >/dev/null 2>&1 \
    || die "the service did not start; see: journalctl -u mecha-vault.service"
fi

# ---- ask the installed thing, not the files --------------------------------

as_owner() {
  # `runuser` and not `sudo -u`, so this check adds nothing to what sudo
  # remembers.
  runuser -u "$owner" -- "$@"
}

if as_owner "$BIN" list >/dev/null 2>"$staging/list.err"; then
  echo "the vault answers $owner at $SOCKET"
else
  cat "$staging/list.err" >&2
  die "installed, and the vault does not answer $owner; see: systemctl status mecha-vault.socket, and journalctl -u mecha-vault.service"
fi

# The page, asked as a browser would: the name is the address's own.
if [ -n "$page" ]; then
  answered=
  if command -v curl >/dev/null; then
    for _ in $(seq 20); do
      answered=$(curl -s -o /dev/null -w '%{http_code}' -H "Host: ${page#https://}" "http://127.0.0.1:$page_port/") || true
      [ "$answered" = 200 ] && break
      sleep 0.5
    done
    [ "$answered" = 200 ] || die "installed, and the vault's page does not answer on port $page_port; see: journalctl -u mecha-vault.service"
    echo "the vault's page answers on this machine's port $page_port"
  else
    echo "note: curl is not here, so the vault's page was not asked"
  fi
  echo "to reach it at $page:"
  echo "    tailscale serve --bg --https=$page_port http://127.0.0.1:$page_port"
  echo "then, to set up a first device: sudo mecha-vault passkey invite"
fi

# Does sudo ask every time? Measured where it can be: when this script was
# reached through sudo, the owner's password is fresh on this terminal. A
# plain command should pass without one, and the vault's should not.
verdict=unmeasured
said=
if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" = "$owner" ]; then
  if as_owner sudo -n true 2>/dev/null; then
    status=0
    # In the C locale, so that sudo's words are the ones looked for.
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
