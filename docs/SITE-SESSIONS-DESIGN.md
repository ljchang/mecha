# Signed-in sites on both systems, and their wall on a Mac

**Proposed 2026-12-22. Nothing here is built, and §5's questions are the
owner's.** What a site session is, is already ruled: `BROWSER-DESIGN.md`
§3 to §8 (BR2, BR3, BR6) and `VAULT-DESIGN.md` §4 and §6. This file adds
the two things those leave out: what holds a site's browser on a Mac,
which both files say is not designed, and an order of steps that builds
Linux and the Mac together.

## 1. What is there today

- The open browser runs on both systems, with its live view. It is never
  signed in.
- The vault runs on both systems as a user of its own, and has the API
  route only. **It has no browser code on either**: no browser service, no
  web page, no passkey, no fill. So signed-in sites are unbuilt on Linux
  too, and most of the work is shared.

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
  console that is the pipe, a random source, and two disks. No network
  device, no socket (vsock) device and no shared folder. The open
  browser's VM has a vsock device by `container`'s construction and denies
  it by a filter; here there is none to deny. The filter stays, since the
  inside program is one for both.
- **Two disks.** The *system disk* is read-only and the same for every
  site: the browser image's contents, compressed (erofs, which the pinned
  kernel reads). The *site's disk* is its profile, one file per site, kept,
  mounted `nosuid,nodev,noexec`. The guest reads the site's filesystem;
  nothing on the Mac does.
- **One VM per session, and one per site at a time**, by §4 of the vault's
  lock on a profile. It is started for a session and powered off at its
  end, so the profile is written out. Two sites are two VMs and two disks.
- **The same kernel and the same browser** as the open browser's VM, both
  already pinned by sha256, and the same inside program and frame layout
  (`browser::inside`, `browser::relay`). The new part inside is an init that
  mounts the disks, drops to `nobody`, and starts that program.
- **The vault's Seatbelt profile covers the helper**, because a child
  inherits it. The helper and its files sit where that profile already
  allows, or are named in it.
- **A site's disk is a signed-in session, so it is kept out of Time
  Machine** as V21's key is. `/var/db` is backed up (`VAULT-DESIGN.md`
  §12.1 item 6), and unlike the store, a profile is not sealed. The service
  makes the disk, marks it excluded, reads the mark back, and refuses to
  start a session on a disk without it.
- **A wall that cannot be built refuses the session by name.** There is no
  fallback to a browser outside it.

**Installing it.** `container` builds the system disk on the owner's side,
as it builds the open browser's image; `install-macos.sh`, already run with
`sudo`, places the disk, the kernel and the helper as root's files that
only root can replace, and records their hashes, which the service checks
before each boot. So `container` is needed to build and not to run. Each
browser update is another `sudo` run: the same cost V13 has for the
vault's binary. The helper needs one entitlement,
`com.apple.security.virtualization`, and an ad-hoc signature carries it, so
no Apple developer account is needed.

### 3.1 What was measured

On the owner's Mac, 2026-12-22 (macOS 27.2.1, Apple silicon), with a
throwaway Swift helper, the pinned kernel, and a disk made from mecha's own
browser image (one holding Chrome for Testing 160.0.8195.19, not today's
pin). Each has its control.

| Question | Found | Control |
|---|---|---|
| Does an ad-hoc signature carry the entitlement? | Yes, the VM starts | Unsigned for it, the same program is refused by name |
| Can a system daemon with no login start a VM? | Yes: a LaunchDaemon as `nobody`, in 0.10 s, with a kernel and no disks | None: it is the case itself |
| Is there any way out but the pipe? | The guest has `lo` only; its virtio devices are two consoles, two disks and the random source | |
| Does Chrome run, with its own sandbox? | Yes, with no `--no-sandbox`; a renderer has `Seccomp: 2`, `NoNewPrivs: 1`, no effective capability and its own PID namespace; page text about 0.7 s after the kernel starts | |
| Does a profile survive a restart? | Yes, `localStorage` is read back in a second VM | A fresh disk has none |
| Is the pipe exact? | 3 MB in and back identical, 0.06 s | |
| Does it start under the vault's Seatbelt profile? | Yes, `daemon_profile` as shipped, unchanged | A kernel outside the vault's folder, and a program outside it, are each refused |
| What does a killed helper leave? | Nothing: after `kill -9` its VM is gone within 2 s | |
| Several at once? | Three started together all loaded a page | |

The killed helper is the largest gain over `container`, whose VMs outlive
their client (`APPLE-CONTAINER-RESEARCH.md` M-C9) and need the reaper.

**Two things the prototype found that the build must hold.** Bytes sent
before the guest has opened the console are lost, so the guest speaks
first and the vault waits for it (the relay's handshake, with the inside
end going first). And a console is a terminal until it is set raw, on a
descriptor kept open.

**Not measured, and in step 1's gate:** the whole of it at once, as
`_mechavault`, under launchd and the profile, with both disks and after a
restart nobody logs in after; the current browser pin; a page over the
relay and the vault's proxy; memory per VM under real sites; a VM across
the Mac's sleep; and a power cut mid-session, which the profile's
filesystem has to come back from.

### 3.2 What was not chosen

| | Why not |
|---|---|
| The owner's `container` | §2: the session would be the owner's processes' to take |
| `container` under `_mechavault` | It wants a login, and the vault's user has none by design |
| Chrome for Mac as `_mechavault`, under Seatbelt with no VM | A second browser, wall and policy to keep beside Linux's, on an interface Apple calls deprecated, with the Mac's own kernel as what a page attacks |
| Linux's `bwrap` jail | Linux only. On Linux it stays the wall, as §4 of the vault has it |

## 4. Build steps, for both systems together

Each step lands on Linux and the Mac before the next starts; the Mac's
tests run on the owner's Mac, as `BROWSER-DESIGN.md` §10 step 7's do.
**This moves one thing the two files had**: there, reading a signed-in site
waited for password fill and emailed codes. Here the owner signs in by hand
first, once per site, in the live view, and the two fills come after. The
site's kept profile is what makes that useful, and each later step then
only makes signing in again less work.

| # | Step | What it gives | Gate, beside the two files' own for the same part |
|---|---|---|---|
| 1 | The wall: the vault's service starts a browser for a site and ends it, through the host-list proxy. No page, no tool. | Nothing visible | §3.1's *not measured* list; a host off the list, and loopback, private and tailnet addresses, are refused by name and number; a killed service leaves no browser; the owner's user cannot read a site's disk |
| 2 | The vault's own web page: its port, passkey enrolment, enrolling a site, and the live view, where the owner signs in. | A signed-in site, kept | An unsigned request, and a signature from another origin, open nothing; no cookie is set; the account shown is checked against the enrolled one; the session survives a restart |
| 3 | `browse_site`, read-only: the driver, the request rule, the interlock's exemption, the owner allowing a kind of read. | mecha reads your sites, in a chat and on a schedule | `BROWSER-DESIGN.md` §10 step 4's, less its fill lines |
| 4 | Password fill, and codes from a stored seed. | Signing in again needs nobody, on password sites | The canary password lines of the same gate |
| 5 | Emailed links and codes. | The same, for sites that email you | `VAULT-DESIGN.md` §9 step 3's |
| 6 | Held writes. | mecha can act on a site, each write approved | `BROWSER-DESIGN.md` §10 step 5's |

Until step 4, a site that signs you out stops the run with a question
that links to the live view, on whatever device the owner has (V3). V3
also says a hand sign-in is "never the main route". Steps 2 and 3 make it
that for a while, which is why the order is a question and not a decision.

The Mac's Seatbelt profile lets the vault listen on its socket only, so
step 2 adds one grant: its page's port, on loopback, behind `tailscale
serve` as on Linux.

Invoice recipes (`VAULT-DESIGN.md` §5) use the same service and page and
can follow step 4. Nothing here changes them.

## 5. For the owner

1. **The Mac's wall is the vault's own VM (§3).** Recommended: yes. The
   cost is a `sudo` run for each browser update.
2. **Sign in by hand first, automatic sign-in after (§4).** Recommended:
   yes. It puts reading signed-in sites three steps away and not five. The
   cost is that until step 4 you sign in again whenever a site signs you
   out.

One choice is the build's and not the owner's: the helper's language. Rust
calling the framework is tried first, since the release has no Swift build
today; if it cannot carry this, the Swift helper of §3.1 is known to work.

## 6. What this does not close

- **Root on the Mac**, which can become the vault's user, as on Linux.
- **A bug in Virtualization.framework** reached from the guest, through a
  console, a disk or the random source. It would land in Apple's VM
  process, not the vault's.
- **What builds the system disk.** The owner's side builds it and `sudo`
  installs it, so a process that already controlled the owner's account at
  that moment could change it, as it could the vault's binary.
- **The site itself**, for which `BROWSER-DESIGN.md` §8.1 stands: another
  person's words inside your account are read by the driver, and many sites
  refuse an automated browser.
