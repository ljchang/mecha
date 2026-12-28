# Signed-in sites on both systems, and their wall on a Mac

**2026-12-28.** Step 4 is implemented for Gmail. See §4 for the
provider limit and the outstanding measurements.

**Ruled 2026-12-22 (§5). Of step 1 (§4), both walls, their installs and the
Mac browser's update of itself are built; the Mac's was installed on the
owner's Mac on 2026-12-22, where the vault's daemon starts the browser. Of
step 2, all three parts are built. Steps 5 and 6 now let mecha open a site and ask the owner about a request.** Still to come in step 1: a restart nobody logs in after. The vault was
installed on Linux on 2026-12-28 and the wall's tests passed in its units;
`HANDOFF.md` says which build is there. The owner on the
first draft, the same day: "i don't want to run a sudo command for each vault
access. that is the entire point of the vault so that I don't need to
supervise". Read as: no use of the vault asks for `sudo`, which was so
already; and nothing routine may lean on the owner, so browser updates may
not need `sudo` (§3) and automatic sign-in comes before reading (§4). The
first draft had both the other way. What a site session is, is already
ruled: `BROWSER-DESIGN.md` §3 to §8 (BR2, BR3, BR6) and `VAULT-DESIGN.md`
§4 and §6. This file adds the two things those leave out: what holds a
site's browser on a Mac, which both files say is not designed, and an
order of steps that builds Linux and the Mac together.

## 1. What is there today

- The open browser runs on both systems, with its live view. It is never
  signed in.
- The vault runs a separate browser for each signed-in site. The owner
  manages the site on the vault page. A kept web chat can show a request
  for a passkey decision (§4).

## 2. Why the Mac cannot reuse the open browser's wall

The open browser's VM is made by Apple's `container`, whose service
belongs to a login (`APPLE-CONTAINER-RESEARCH.md`, *A daemon, and a login
session*). The vault's service is a LaunchDaemon under `_mechavault`,
which has no login, and `apple/container#1514`, the request to use it
from a LaunchDaemon, is open.

Running a site's browser under the owner's `container` instead would put
the signed-in profile and its VM in the owner's hands: any process of the
owner's could copy the disk or `container exec` into the session. That is
the third row of `VAULT-DESIGN.md` §3's table, which V13 ruled out.

## 3. The wall on a Mac: the vault's own VM

**The vault starts a Linux VM itself, through Apple's
Virtualization.framework, with no `container`.** A small helper program,
started by the vault as its child, holds one VM for one site session.

Page → Chromium's sandbox → the guest → the VM → the helper's standard
input and output → the vault's proxy, which holds the site's host list.

- **The devices are the whole reach**: a console for the kernel's log, a
  console that is the pipe, a random source, and three disks. No network
  device, no socket (vsock) device and no shared folder. The open
  browser's VM has a vsock device by `container`'s construction and denies
  it by a filter; here there is none to deny. The filter stays, since the
  inside program is one for both.
- **Three disks.** The *system disk* is read-only and the same for every
  site: what Chrome needs around it, compressed (erofs, which the pinned
  kernel reads). The
  *browser's disk* is Chrome alone, read-only, so that it can be replaced by
  itself (SS3). The *site's disk* is its profile, one file per site, kept,
  mounted `nosuid,nodev,noexec`. The guest reads the site's filesystem;
  nothing on the Mac does.
- **One VM per session, and one per site at a time**, by §4 of the vault's
  lock on a profile. At a session's
  end the vault asks the browser to close; the VM's first program then
  unmounts the site's disk and powers off. A session that is killed instead
  leaves what a pulled plug would, for the filesystem's journal. Two sites are two VMs and two disks.
- **No UDP leaves**, whatever Chrome's flags say: the guest has nothing
  but `lo`. The vault's two flags for it (`VAULT-DESIGN.md` §4, WebRTC's
  direct routes and QUIC) are passed as well.
- **The same kernel** as the open browser's VM, pinned by sha256; the same
  build of Chrome to begin with, which then moves by itself (SS3); and the same inside program and frame layout
  (`browser::inside`, `browser::relay`). The vault compiles mecha-core's own files, by
  path and not from a copy, as the browser image's build does, and links
  nothing of `mecha-core` (`tests/no_edge.rs`). One source, so the two
  cannot drift; a test holds the VM's pins to the image's. The new part inside is an init that
  mounts the disks, drops to `nobody`, and starts that program.
- **The vault's Seatbelt profile covers the helper**, because a child
  inherits it. The profile names the two programs the vault may run, so it
  gains one line, for the helper, and one for reading root's copies of the
  disks and kernel. It is the vault's profile and so wider than the helper
  needs (§6).
- **A site's disk is a signed-in session, so it is kept out of Time
  Machine** as V21's key is. `/var/db` is backed up (`VAULT-DESIGN.md`
  §12.1 item 6), and unlike the store, a profile is not sealed. The service
  makes the disk, since a site is added long after the install, marks it
  excluded by setting the attribute itself (§3.1), reads the mark back, and
  refuses to start a session on a disk without it.
- **A wall that cannot be built refuses the session by name.** There is no
  fallback to a browser outside it.

**Installing it takes `sudo` once; using it and updating the browser take
none.** `install-macos.sh`, already run with `sudo`, places the vault's
binary, the helper, the kernel and the system disk, root's files that only
root can replace. The kernel is proven by the sha256 mecha already pins, not
by where it came from. **Apple's `container` is needed to install this and
never to use it**: the kernel is copied from it and the system disk built
with it (`scripts/vault/build-disks-macos.sh`), and a Mac without it is told
so by that script. No session or update touches it. It needs Apple silicon:
the kernel, the system disk and the builds the vault fetches are all arm64.
The first browser's disk is placed with them, built
from the open browser's pin, so a new Mac has one before its first update,
and that build is the oldest the vault will ever take. No session,
sign-in or scheduled run asks for anything. With a browser the service runs
from boot; it tries the browser at each start and looks for a newer one
every day, and `mecha-vault browser` says how both went, so an update that
stopped is not silent (`site/keep.rs`). The helper needs one
entitlement, `com.apple.security.virtualization`, and an ad-hoc signature
carries it, so no Apple developer account is needed.

**The vault updates its own browser.** A browser goes stale with every
stable release, so an update that waits for the owner is supervision. The
service fetches the new build from Google itself, without root, into its
own folder (SS3, §5). Nothing the owner's processes hand over is taken, so
they cannot swap the browser that holds a session. The fetch obeys the rule
the vault's other requests do (`VAULT-DESIGN.md` §3, `attach.rs`): on every
hop, Google's own hosts only, resolved once, an internal address refused,
and the connection made to the address that was checked. A build older than the
one in use is refused, one that fails the vault's checks leaves the one
before in place, and a session in progress keeps the browser it started
with. A new version of the vault's own binary still takes `sudo`, as V13 has it on
both systems.

### 3.1 What was measured

On the owner's Mac, 2026-12-22 (macOS 27.2.1, Apple silicon), with a
throwaway Swift helper, the pinned kernel, and a disk made from mecha's own
browser image (one holding Chrome for Testing 160.0.8195.19, not today's
pin).

| Question | Found | Control |
|---|---|---|
| Does an ad-hoc signature carry the entitlement? | Yes, the VM starts | Unsigned for it, the same program is refused by name |
| Can a system daemon with no login start a VM? | Yes: a LaunchDaemon as `nobody`, in 0.10 s, with a kernel and no disks | None: it is the case itself |
| Is there any way out but the pipe? | The guest has `lo` only; its virtio devices are two consoles, two disks and the random source | With a network device added to the same VM, the guest shows `eth0` and `virtio_net` |
| Does the pinned kernel read the system disk? | Yes: `CONFIG_EROFS_FS=y`, and it boots from one | None: it is the case itself |
| Does Chrome run, with its own sandbox? | Yes; a renderer has `Seccomp: 2` and its own PID namespace; page text about 0.7 s after the kernel starts | With `--no-sandbox`, `Seccomp: 0` and no namespace of its own |
| Does a profile survive a restart? | Yes, `localStorage` is read back in a second VM | A fresh disk has none |
| Is the pipe exact? | 3 MB in and back identical, 0.06 s | None taken |
| Does it start under the vault's Seatbelt profile? | Yes, under `daemon_profile`'s rules with the helper as the program they are written for. The vault starting it needs the helper added to the programs it may run (§3) | A kernel outside the vault's folder, and a program outside it, are each refused |
| What does a killed helper leave? | Nothing: its VM's process, listed before `kill -9`, is gone 2 s after | None taken |
| Several at once? | Three started together all loaded a page | None taken |
| Can a program under that profile keep a disk out of Time Machine by itself? | Yes: it sets V21's attribute with `fsetxattr`, and `tmutil isexcluded` says `[Excluded]` | A file beside it without the attribute is `[Included]`; outside its folder it cannot make the file |

The killed helper is the largest gain over `container`, whose VMs outlive
their client (`APPLE-CONTAINER-RESEARCH.md` M-C9) and need the reaper.

**Two things the prototype found that the build must hold.** Bytes sent
before the guest has opened the console are lost, so the guest speaks
first and the vault waits for it (the relay's handshake, with the inside
end going first). And a console is a terminal until it is set raw, on a
descriptor kept open.

**Not measured, and in step 1's gate:** the whole of it at once, as
`_mechavault`, under launchd and the profile, with all three disks and after a
restart nobody logs in after; the current browser pin; a page over the
relay and the vault's proxy; memory per VM under real sites; a VM across
the Mac's sleep; and a power cut mid-session, which the profile's
filesystem has to come back from.

### 3.2 What was not chosen

| | Why not |
|---|---|
| The owner's `container` | §2: the session would be the owner's processes' to take |
| `container` under `_mechavault` | It wants a login, and the vault's user has none by design |
| Chrome for Mac as `_mechavault`, under Seatbelt with no VM | A third browser to keep, beside the image's and Linux's host one, on an interface Apple calls deprecated, with the Mac's own kernel as what a page attacks |
| Linux's jail | Linux only; §3.3 is Linux's own wall |

### 3.3 The wall on Linux

`VAULT-DESIGN.md` §4 has the service start Chrome itself and names no wall.
As installed, it cannot: the unit forbids new namespaces
(`RestrictNamespaces`), which Chrome's sandbox and `bwrap` both need, and
memory that is written and then run (`MemoryDenyWriteExecute`), which
Chrome's JavaScript needs. Loosening the unit that holds the key, for the
one program that runs strangers' code, is the wrong trade.

**So the browser gets a unit of its own**, and the vault's stays as it is.
A second socket, which only the vault's user can open, starts one instance
of a browser service per connection (`Accept=yes`), and that connection is
its standard input and output: the same one pipe as the Mac's. The browser
service runs as a user of its own, not the vault's, with no network
(`PrivateNetwork=yes`), no home, no capability and its own `/tmp`, and
reads neither the vault's directory nor its key. Its own state directory
holds the sites' profiles, `0700`. Closing the connection ends the
instance and everything in it. The vault, which opens the connection, is
what keeps a site to one session at a time.

**Two sites run as one user there**, so `0700` does not keep one site's
browser from another's profile, as two disks do on the Mac. Before it
starts Chrome, the instance shuts itself out of every profile but the one
it was started for (Landlock, which Chrome's processes inherit and cannot
undo). A kernel without it refuses the session. It is a line of
step 1's gate (§4).

Inside is the same program as on the Mac, so the proxy, the host list and
the frame layout are one for both.

**Measured 2026-12-22**, in a Debian VM with systemd as its first program
(kernel 6.18, arm64, Chrome 159.0.8154.112), under a unit with the lines
above and the rest of the vault unit's except the two it cannot have:

| Question | Answer | Control |
|---|---|---|
| Does Chrome keep its own sandbox? | Yes: each page's process has a user and a process namespace of its own | With `--no-sandbox` they have neither |
| And where namespaces are refused? | Chrome ends with "No usable sandbox!" and opens nothing | The same unit with `RestrictNamespaces=yes` is that case |
| Can one site's instance read another's profile? | No, with Landlock, and Chrome runs the same under it | Without it, the same user reads it |
| Can it read the vault's key, or see a network? | No; `lo` only | None taken |
| Is the connection the instance? | One starts per connection, 3 MB comes back whole, and closing it ends it | Another user is refused at the socket |

The built service, placed by `install.sh --site` in the same VM, passes the
Mac's own tests of hosts, sessions and sandbox (`site/wall_tests.rs`, eight
runs). On an arm64 Ubuntu 24.04 host whose AppArmor restricts user namespaces
(2026-12-28, Google's Chrome 159), the installed units pass every wall test,
Chrome's own sandbox included. Not measured: x86_64.

### 3.4 The window the owner signs in to by hand

**A site that asks whether a person is there gets one, in an ordinary
Chrome.** The vault's own browser has no window and is driven over DevTools,
and a human check refused it even with the owner clicking (2026-12-23). The
same check passed when the owner clicked it in a Chrome with a window and
nothing attached (2026-12-24). So the wall has a second mode: Chrome on a
screen of its own (`Xvfb`), the screen's picture sent to the vault's page,
and the owner's clicks and keys put on that screen. Nothing is disguised, no
check is answered by mecha, and the profile is the site's own, so what the
owner signs in to is what the vault opens afterwards.

It takes "Sign in myself" on the vault's page and the same passkey signature
as "Open". It ends at "I am signed in", at fifteen minutes, or after ninety
seconds unseen. The vault then opens the site as it does for itself and says
whether it is signed in there; the owner's word is not taken for it.

**What holds without DevTools:**

| | How |
|---|---|
| A main page opens only on the hosts the site may open | An extension the policy forces in, with the list asked of the wall. `URLBlocklist` cannot do it: it stops a page's frames as well |
| Nothing leaves before that rule is set | The wall's relay takes no connection until the extension has said so. Before it did, Chrome brought back the last session's tab first, and a page off the list was asked for in 5 of 20 starts; since, 0 of 40 |
| Any request is to a host on the list | The vault's proxy, as in the other mode |
| Nothing is saved, printed, opened from the disk, or looked at with developer tools | Policy (`site/window.rs`), which only this mode has: `DeveloperToolsAvailability` also ends the pipe the other mode is driven by |
| Nothing the vault sends reaches Chrome except as a click or a key | The screen's own socket, with a key only the wall's program and Chrome are given |

**It is closed as a person closes it, with its own key.** Told by a signal,
Chrome takes the machine to be going down and ends in the middle of writing
its cookies: three of four sign-ins were lost that way in the Mac's VM
(2026-12-27). Cookies that last for a session need the policy
`RestoreOnStartup` beside the flag; with the flag alone they went at every
close.

**On Linux it is a second pair of units** (`mecha-vault-site-window.socket`
and `@.service`), the first pair's twin with the window's policy bound over
Chrome's own, and the machine needs the package `xvfb`. On a Mac both are
in the disk that `install-macos.sh --site` places.

Measured on the owner's Mac (2026-12-27): 1.2 s to open in the wall, about
2 s to the first picture on the page, some 50 ms from a key to the picture
that shows it, 1.5 s for the check afterwards.

**The screen runs without OpenGL.** Xvfb loads the machine's own graphics
driver for it, and NVIDIA's crashes in a wall that shows it no device, so on
such a machine no window opened (arm64, 2026-12-28; containers without the
driver had passed). Chrome draws in software and does not ask for it.

**Not covered**: a site that signs in only with its own passkey; "Sign in
with Google" and anything else that opens a second window; pasting; letters
the screen has no key for, which are refused whole. Not measured: the
owner's network, x86_64.

**What Chrome asks for by itself** (Linux arm64, 2026-12-27; a window held
open for 40 s, twice, on Google's own Chrome 159 and on Chrome for Testing
159): nothing on a first start, and on the second one request to
`update.googleapis.com`, which the wall refuses (it looks like the check
`BROWSER-DESIGN.md` §12.2 item 8 found no setting for). Google's build also
asked `clients2.google.com` for two extensions it adds itself, though the
policy lets none be installed; `--disable-default-apps` ends that.

## 4. Build steps, for both systems together

Each step lands on Linux and the Mac before the next starts; the Mac's
tests run on the owner's Mac, as `BROWSER-DESIGN.md` §10 step 7's do.
Signing in is automatic before anything reads a site, as the two files
have it and as V3 rules.

| # | Step | What it gives | Gate, beside the two files' own for the same part |
|---|---|---|---|
| 1 | The wall: the vault's service starts a browser for a site and ends it, through the host-list proxy, and updates that browser itself. The service gains no web page and mecha no tool. | Nothing visible | §3.1's *not measured* list; a host off the list, and loopback, private and tailnet addresses, are refused by name and number; a killed service leaves no browser; the owner's user cannot read a site's disk; one site's browser cannot read another site's profile, with both running; an update lands with no `sudo`, and one from another host, one whose host resolves to an internal address, one that fails the checks, or an older one is refused |
| 2 | The vault's own web page: its port, passkey enrolment, adding a password, enrolling a site, and the live view as the fallback. | Sites set up from any device | An unsigned request, and a signature from another origin, open nothing; no cookie is set; a session survives a restart |
| 3 | Password fill, and codes from a stored seed. | Signing in needs nobody, on password sites | `VAULT-DESIGN.md` §9 step 2's fill lines; the account shown is checked against the enrolled one |
| 5 | `browse_site`, read-only: the driver, the request rule, the interlock's exemption, the owner allowing a kind of read. | mecha reads your sites, in a chat and on a schedule | `BROWSER-DESIGN.md` §10 step 4's, and step 5's line that an allowed kind added without the passkey is refused |
| 4 | Emailed links and codes. Built after step 5 (SS5). | The same, for sites that email you | `VAULT-DESIGN.md` §9 step 3's |
| 6 | Held writes. | mecha can act on a site, each write approved | `BROWSER-DESIGN.md` §10 step 5's |

**Step 4, as built 2026-12-28.** Enrolment, automatic sign-in and the
harness mail lookup use the same rules on both systems. Graph cannot show
that the headers are complete, so Outlook goes to the owner. Scripted
browsers and mail fixtures exercise the handoff. The live three-day
passwordless test and the checks on installed browsers remain open.

**Step 5, as built 2026-12-27.** Built: the reading at the vault, the
driver, the exemption, `propose_browse` with a `site`, and the schedule
checks. Opening the live view takes the site away from the driver.

**Step 6.** A kept web chat or a browse released there can wait fifteen
minutes for an answer to a request. The vault shows the whole request
and asks for a passkey for one send or for a standing kind. It remembers
kinds on the signed site and applies them from the first load. See
`BROWSER-DESIGN.md` §6 and §8.1 for what can vary and what a page can
still do. A screenshot on the card, unattended writes waiting in Needs
you and a weekly count of holds are not built.

**Where the owner is still needed**, so that it is said once: setting up a
site, with a passkey; a CAPTCHA, a new-device check or a code, in a window of
the owner's own (§3.4). A site that signs in only by its own passkey or through
Google is not reached yet. And the first time
a site needs a new kind allowed, or a single write approved, the
owner can answer on its chat card. Outside a kept web chat the driver
says what is left for the owner.

The Mac's Seatbelt profile lets the vault listen on its socket only, so
step 2 adds one grant: its page's port, on loopback, behind `tailscale
serve` as on Linux.

**Step 2 lands in three parts**: the page, the passkey and approving with it
(built); adding a password and enrolling a site there (built, first as two forms and
since 2026-12-23 as one, SS4); the live view (built: pictures asked for one at a time, as the
open browser's are, and not a screencast). The
owner agreed to the page having an address of its own on the tailnet, on a
port of its own (2026-12-22). The first passkey is enrolled with a code from
`sudo mecha-vault passkey invite`, once; one that is enrolled invites the
next.

Invoice recipes (`VAULT-DESIGN.md` §5) use the same service and page and
can follow step 3. They run in this same
browser: a recipe's steps are the vault's, and only the window moves out of
its process.

## 5. Rulings

| # | Ruling |
|---|---|
| SS1 | **On a Mac a site's browser runs in the vault's own VM (§3), and step 1 is built on both systems** (2026-12-22). Asked as "Do you approve building the Mac side with the vault running its own small VM, starting with step one on both Linux and the Mac?"; the owner's answer was "yes". |
| SS2 | **Nothing routine waits for the owner** (2026-12-22): the owner's words at the top of this file. They were about each access; that they also reach browser updates and the order of steps was this file's reading, put to the owner before the same "yes". |
| SS3 | **The Mac's vault takes its browser updates from Google itself; a signed mecha release is the ruled fallback** (2026-12-22). Asked as SSO1 with the table below, (a) recommended; the owner's answer was "that's fine either google or our github". Read as: (a) is built, and if measuring it fails, (b) needs no new question. |
| SS4 | **Adding a password and setting up a site are one form** (2026-12-23). The owner: "I'm finding adding a site and adding password to be confusing. what's the difference? and why can't they be combined?", and after the answer, "I definitely want them combined." The owner gives an address, a login and a password; the vault looks at the site for the rest, and one passkey confirmation saves and approves all of it. A token or a code's setup key is still added at the terminal. |
| SS5 | **`browse_site` (step 5) is built before emailed links and codes (step 4)** (2026-12-27). Put to the owner with the cost, that a site which emails a code needs the owner in the live view until step 4 is built; the answer: "sure, it seems like that is something we will be using more than the email signed in links. but honestly we want both". Read as: the order changes, and step 4 follows it. |

**What SS3 chose between.** It is a question for the Mac only. On Linux a
site session runs the host's own Chrome, which the system's package manager
keeps current.

| | Who could put a bad browser in front of your sessions | Cost |
|---|---|---|
| (a) **Google, directly.** The vault itself fetches the stable Chrome for Testing build from Google's own listing over HTTPS. **Recommended** | Google, or whoever could answer for Google's servers over HTTPS: no hash or signature of mecha's is over the bytes | mecha has not tested that build first. A build that fails the vault's own checks (it boots, keeps its sandbox, asks for nothing the page did not) is dropped and the one before stays |
| (b) A mecha release, signed by its GitHub workflow | Whoever takes over the repository or its workflow | A browser fix waits for a mecha release; a key to keep |
| (c) A key the owner holds | Whoever takes the key, which sits on a machine the owner's processes run on | The owner signs each update, which SS2 rules out |

Under (a) Chrome sits on a read-only disk of its own, apart from the system
disk that `sudo` installs, and is unpacked inside a VM with no network, so
the Mac never parses the download. The system disk's own libraries then
change only with the vault's binary. Google's listing was read on
2026-12-22 and names a stable Linux arm64 build; the rest of (a) is not
measured, and the rest of step 1 does not wait for it.

**The helper is Rust**, which §3.1's Swift one showed the way for: the same
program through the `objc2-virtualization` crate, ad-hoc signed, booted the
same disk under the vault's profile, loaded the page, and carried the 3 MB
exactly (2026-12-22). So a release needs no Swift build.

## 6. What this does not close

- **Root on the Mac**, which can become the vault's user, as on Linux.
- **The Mac's helper could read what the vault can.** It runs under the
  vault's own profile, which reads the key and opens connections, where
  Linux's browser unit can do neither (§3.3). Its code does neither, and
  reads nothing the guest sends: it hands the VM its two descriptors. It
  cannot drop the rest by itself: macOS refuses a second sandbox inside a
  first (measured 2026-12-22; outside one, the same call takes both away).
  Closing it takes a launchd service of the helper's own.
- **Who answers at the page's address.** `tailscale serve` decides it, and
  where the owner's account may change that without a password (a Mac, or a
  Linux machine that made the owner its operator), so may any process of the
  owner's. It could put a page of its own at the vault's exact address,
  read what is typed there, and show one act while the passkey signs
  another. The port keeps out a taken-over web page; it does not keep out a
  program already running as the owner, which could as well sit between the
  owner and `sudo` in a terminal.
- **A disk taken out of the Mac, with FileVault off.** A site's disk is a
  signed-in session in the clear, and FileVault is what covers it, as it
  covers the vault's key there (V21).
- **A bug in Virtualization.framework** reached from the guest, through a
  console, a disk or the random source. It would land in Apple's VM
  process, not the vault's.
- **What builds the system disk.** The owner's side builds it with
  `container` and `sudo` places it, so a process that already controlled the
  owner's account at that moment could change it, as it could the vault's
  own binary, built the same way. After that it is out of reach.
- **Google, for the browser it builds** (SS3), as on any machine that runs
  Chrome. Its build is taken over HTTPS with nobody there, and is the one
  download here that no sha256 in mecha pins: the listing gives none.
- **The site itself**, for which `BROWSER-DESIGN.md` §8.1 stands: another
  person's words inside your account are read by the driver, and many sites
  refuse an automated browser.
