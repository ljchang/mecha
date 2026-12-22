//! The open browser on a Mac, with Apple's `container` (`BROWSER-DESIGN.md`
//! §10 step 7, §12). No CI runner can host `container`, so these run on the
//! owner's Mac only, with `--features macos-vm-tests` and
//! `MECHA_TEST_REQUIRE_BACKENDS=1`, where a Mac that cannot start the VM is
//! a failure rather than a skip. The image must be built first
//! (`mecha features enable browser`).
//!
//! Unit tests of this crate, not a target under `tests/`: they load pages
//! a fixture serves on the Mac's loopback, which takes the proxy's test
//! waiver (`Policy::for_tests`), and that exists only under `cfg(test)`.
//! An integration target is another crate and would need the waiver
//! compiled into a build that is not a test build.
//!
//!     MECHA_TEST_REQUIRE_BACKENDS=1 cargo test -p mecha-core --lib \
//!         --features macos-vm-tests browser::vm_tests
//!
//! Every check that a wall holds has its control beside it where one is
//! possible: the same probe through a VM given what the wall withholds.

use std::net::SocketAddr;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::browser::chrome::{Chrome, Launcher};
use crate::browser::inside::Inside;
use crate::browser::proxy::Policy;
use crate::browser::vm::{self, Owner, Vm};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

/// The real launcher, or `None` to skip; with
/// `MECHA_TEST_REQUIRE_BACKENDS=1`, a Mac that cannot start the browser
/// fails here.
fn launcher() -> Option<Launcher> {
    let require = std::env::var("MECHA_TEST_REQUIRE_BACKENDS").as_deref() == Ok("1");
    // The image this source tree builds, built once if it is not (the one
    // step with a network); a no-op once built.
    static BUILT: std::sync::OnceLock<Result<String, String>> = std::sync::OnceLock::new();
    if let Err(why) = BUILT.get_or_init(|| vm::build_image().map_err(|e| format!("{e:#}"))) {
        assert!(!require, "the browser's image could not be built: {why}");
        eprintln!("skipped: {why}");
        return None;
    }
    match Launcher::find().and_then(|l| l.preflight().map(|()| l)) {
        Ok(found) => Some(found),
        Err(why) => {
            assert!(!require, "this Mac cannot start the browser: {why}");
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// An origin on the Mac's loopback that answers with `body` and counts.
async fn origin(body: &'static str) -> (u16, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    tokio::spawn({
        let hits = Arc::clone(&hits);
        async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                hits.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf).await;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        }
    });
    (port, hits)
}

/// `site.example` is the fixture on the Mac's loopback, admitted on
/// purpose; `rebind.example` resolves there too and is not admitted; every
/// other name and number meets the real list.
fn policy() -> Policy {
    Policy::for_tests(
        |host, port| match host.as_str() {
            "site.example" | "rebind.example" => vec![SocketAddr::from(([127, 0, 0, 1], port))],
            other => other
                .parse::<std::net::IpAddr>()
                .map(|ip| vec![SocketAddr::new(ip, port)])
                .unwrap_or_default(),
        },
        |host| host == "site.example",
    )
}

async fn page(chrome: &Chrome) -> String {
    let cdp = chrome.cdp();
    let target = cdp
        .call(None, "Target.createTarget", json!({"url": "about:blank"}))
        .await
        .unwrap();
    let attached = cdp
        .call(
            None,
            "Target.attachToTarget",
            json!({"targetId": target["targetId"], "flatten": true}),
        )
        .await
        .unwrap();
    let session = attached["sessionId"].as_str().unwrap().to_string();
    cdp.call(Some(&session), "Page.enable", json!({}))
        .await
        .unwrap();
    session
}

async fn open(chrome: &Chrome, session: &str, url: &str) {
    let mut events = chrome.cdp().events();
    chrome
        .cdp()
        .call(Some(session), "Page.navigate", json!({"url": url}))
        .await
        .unwrap();
    let loaded = async {
        while let Ok(e) = events.recv().await {
            if e.method == "Page.loadEventFired" {
                return;
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(20), loaded).await;
}

async fn eval(chrome: &Chrome, session: &str, expression: &str) -> Value {
    chrome
        .cdp()
        .call(
            Some(session),
            "Runtime.evaluate",
            json!({"expression": expression, "awaitPromise": true, "returnByValue": true}),
        )
        .await
        .unwrap()["result"]["value"]
        .take()
}

fn container(vm: &Vm) -> Command {
    let mut c = Command::new(&vm.container);
    c.env_clear();
    c
}

/// Whether a VM of this name is listed, stopped ones included.
fn listed(vm: &Vm, name: &str) -> bool {
    let out = container(vm)
        .args(["list", "--all", "--format", "json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    vm::parse_list(&String::from_utf8_lossy(&out.stdout))
        .unwrap()
        .iter()
        .any(|l| l.id == name)
}

/// The run's own `container run` arguments, for a probe of the wall
/// itself: `edit` changes them (the control), and `command` replaces the
/// inside program.
fn probe_args(
    vm: &Vm,
    name: &str,
    edit: impl FnOnce(&mut Vec<String>),
    command: &[&str],
) -> Vec<String> {
    let inside = Inside {
        browser: vm::BROWSER.into(),
        args: vec![],
        probe: true,
        dictionaries: None,
    };
    let owner = Owner {
        pid: std::process::id(),
        started: vm::process_started(std::process::id()).unwrap(),
    };
    let mut args = vm.args(name, &owner, &inside).unwrap();
    assert_eq!(args.pop().as_deref(), Some(vm::INSIDE_PROGRAM));
    edit(&mut args);
    args.extend(command.iter().map(|s| s.to_string()));
    args
}

fn with_a_network(args: &mut Vec<String>) {
    let at = args.iter().position(|a| a == "--network").unwrap();
    args[at + 1] = "default".into();
    args.retain(|a| a != "--no-dns");
}

/// VMs of this test's, deleted by name when dropped, passed or panicked.
struct Deleted(std::path::PathBuf, Vec<String>);

impl Drop for Deleted {
    fn drop(&mut self) {
        for name in &self.1 {
            let _ = Command::new(&self.0)
                .env_clear()
                .args(["delete", "--force", name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// A directory of this test's, removed when dropped, passed or panicked.
struct Scratch(
    std::path::PathBuf,
    #[allow(dead_code)] crate::testdir::TestDir,
);

impl Scratch {
    fn new(what: &str) -> Scratch {
        let dir = crate::testdir::TestDir::new(what);
        Scratch(dir.as_path().to_path_buf(), dir)
    }
}

/// The Mac's IPv4 addresses, loopback among them.
fn mac_addresses() -> Vec<String> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list`, freed below by freeifaddrs.
    assert_eq!(unsafe { libc::getifaddrs(&mut list) }, 0);
    let mut at = list;
    while !at.is_null() {
        // SAFETY: each node is the kernel's, alive until freeifaddrs.
        let ifa = unsafe { &*at };
        // SAFETY: a non-null ifa_addr points at a sockaddr.
        if !ifa.ifa_addr.is_null()
            && i32::from(unsafe { (*ifa.ifa_addr).sa_family }) == libc::AF_INET
        {
            // SAFETY: an AF_INET address is a sockaddr_in.
            let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
            found.push(std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)).to_string());
        }
        at = ifa.ifa_next;
    }
    // SAFETY: the list getifaddrs gave, freed once.
    unsafe { libc::freeifaddrs(list) };
    found.sort();
    found.dedup();
    found
}

/// A name for a VM a test starts itself, marked in use: these carry this
/// process's labels, and a launch beside them sweeps, which would reap an
/// unmarked one as a VM of this process's whose call had ended.
fn name() -> String {
    let name = unmarked_name();
    vm::mark_in_use(&name);
    name
}

fn unmarked_name() -> String {
    format!("{}test-{}", vm::NAME_PREFIX, uuid::Uuid::new_v4().simple())
}

/// The whole path: a page on an admitted host loads through the VM, the
/// pipe and the proxy, and is read back; the browser asks for nothing the
/// page did not, with a form focused (autofill and spellcheck are the
/// errands §12.4 measured); a script on that page cannot reach a service on
/// the Mac by number, by name or by a host the policy resolves to it.
#[tokio::test]
async fn a_page_loads_through_the_vm_and_reaches_nothing_on_the_mac() {
    let Some(launcher) = launcher() else { return };
    let (port, hits) = origin(
        "<title>fixture page</title><p id=x>read through the proxy</p>\
         <form><input name=q autocomplete=on><textarea id=t>speling</textarea></form>",
    )
    .await;
    let (secret_port, secret_hits) = origin("the model server").await;
    let chrome = Chrome::launch(&launcher, policy(), CancellationToken::new())
        .await
        .unwrap();
    let session = page(&chrome).await;
    open(&chrome, &session, &format!("http://site.example:{port}/")).await;
    assert_eq!(
        eval(&chrome, &session, "document.title").await,
        "fixture page"
    );
    assert_eq!(
        eval(
            &chrome,
            &session,
            "document.getElementById('x').textContent"
        )
        .await,
        "read through the proxy"
    );
    assert!(hits.load(Ordering::SeqCst) >= 1);
    eval(&chrome, &session, "document.getElementById('t').focus()").await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let own = chrome.refusals();
    assert!(
        own.is_empty(),
        "the browser asked for hosts no page did: {own:?}"
    );

    for target in [
        format!("http://127.0.0.1:{secret_port}/"),
        format!("http://localhost:{secret_port}/"),
        format!("http://rebind.example:{secret_port}/"),
    ] {
        eval(
            &chrome,
            &session,
            &format!("fetch('{target}', {{mode: 'no-cors'}}).then(() => 'answered').catch(() => 'failed')"),
        )
        .await;
    }
    assert_eq!(
        secret_hits.load(Ordering::SeqCst),
        0,
        "a page reached a service on the Mac"
    );
    let refused: Vec<String> = chrome.refusals().into_iter().map(|r| r.host).collect();
    for host in ["127.0.0.1", "localhost", "rebind.example"] {
        assert!(
            refused.iter().any(|h| h == host),
            "{host} not in {refused:?}"
        );
    }
}

/// Chromium's own sandbox is on in the VM: each renderer is in a user
/// namespace of its own with seccomp filtering, and no process of the
/// browser was given `--no-sandbox`.
#[tokio::test]
async fn chromiums_sandbox_is_on_in_the_vm() {
    let Some(launcher) = launcher() else { return };
    let (port, _) = origin("<title>sandbox</title>").await;
    let chrome = Chrome::launch(&launcher, policy(), CancellationToken::new())
        .await
        .unwrap();
    let session = page(&chrome).await;
    open(&chrome, &session, &format!("http://site.example:{port}/")).await;
    let name = chrome.vm_name().expect("a Mac's run has a VM").to_string();
    let script = r#"init=$(readlink /proc/1/ns/user)
for p in /proc/[0-9]*; do
  c=$(tr '\0' ' ' < $p/cmdline 2>/dev/null)
  case "$c" in /opt/chrome/*) ;; *) continue;; esac
  case "$c" in *no-sandbox*) echo "NOSANDBOX $c";; esac
  case "$c" in *type=renderer*)
    echo "RENDERER $(awk '/^Seccomp:/{print $2}' $p/status) $( [ "$(readlink $p/ns/user)" = "$init" ] && echo shared || echo own )";;
  esac
done"#;
    let out = container(&launcher.vm)
        .args(["exec", &name, "sh", "-c", script])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!said.contains("NOSANDBOX"), "{said}");
    let renderers: Vec<&str> = said.lines().filter(|l| l.starts_with("RENDERER")).collect();
    assert!(!renderers.is_empty(), "no renderer found: {said}");
    for line in renderers {
        assert_eq!(line, "RENDERER 2 own", "{said}");
    }
}

/// No VM outlives its run: dropping the browser deletes its VM by name.
#[tokio::test]
async fn no_vm_outlives_its_run() {
    let Some(launcher) = launcher() else { return };
    let chrome = Chrome::launch(&launcher, policy(), CancellationToken::new())
        .await
        .unwrap();
    let name = chrome.vm_name().unwrap().to_string();
    assert!(listed(&launcher.vm, &name));
    drop(chrome);
    let began = Instant::now();
    while listed(&launcher.vm, &name) {
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "{name} outlived its run"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// M-C9's case: a VM whose owner was killed is deleted by the sweep, and a
/// VM whose owner is alive is left (the control). A VM of this process's
/// that is not in use, its call ended and its delete failed, is deleted
/// too, though its owner is alive.
#[tokio::test]
async fn the_sweep_reaps_a_vm_whose_owner_is_gone_and_leaves_a_live_ones() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let mut owner = Command::new("/bin/sleep").arg("600").spawn().unwrap();
    let owner_started = vm::process_started(owner.id()).unwrap();
    let boot = |name: &str, pid: u32, started: &str| {
        let status = container(vm)
            .args([
                "run",
                "-d",
                "--name",
                name,
                "--label",
                &format!("{}={pid}", vm::LABEL_PID),
                "--label",
                &format!("{}={started}", vm::LABEL_STARTED),
                "--network",
                "none",
                &vm.image,
                "sleep",
                "600",
            ])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    };
    let (orphan, live, ended) = (name(), name(), unmarked_name());
    // All deleted whatever happens below, a failed assertion included.
    let _cleanup = Deleted(
        vm.container.clone(),
        vec![orphan.clone(), live.clone(), ended.clone()],
    );
    boot(&orphan, owner.id(), &owner_started);
    let me = std::process::id();
    boot(&live, me, &vm::process_started(me).unwrap());
    boot(&ended, me, &vm::process_started(me).unwrap());
    owner.kill().unwrap();
    owner.wait().unwrap();

    // The other tests' launches sweep too, so the orphan may be gone by
    // another sweep's hand; what is held is that it is gone and the live
    // one is not, whichever sweep did it.
    let swept = vm.sweep().unwrap();
    assert!(!swept.reaped.contains(&live), "{swept:?}");
    assert!(
        !listed(vm, &orphan),
        "{orphan} outlived its owner's sweep: {swept:?}"
    );
    assert!(listed(vm, &live), "a live run's VM was touched");
    assert!(
        !listed(vm, &ended),
        "{ended}, this process's and not in use, outlived the sweep: {swept:?}"
    );
}

/// A reaper that cannot ask refuses the start: never a VM it could not
/// later reap.
#[tokio::test]
async fn a_reaper_that_cannot_query_refuses_the_start() {
    let Some(real) = launcher() else { return };
    let dir = Scratch::new("vm-test");
    let fake = dir.0.join("container");
    std::fs::write(&fake, "#!/bin/sh\necho 'the service is gone' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let broken = Launcher {
        vm: Vm {
            container: fake,
            ..real.vm.clone()
        },
        ..real
    };
    let why = broken.preflight().unwrap_err();
    assert!(why.contains("reaper"), "{why}");
    let err = Chrome::launch(&broken, policy(), CancellationToken::new())
        .await
        .err()
        .expect("the start is refused");
    assert!(format!("{err:#}").contains("reaper"), "{err:#}");
}

/// A start whose VM never answers ends with a named timeout, not a hang
/// (`apple/container#1884`).
#[tokio::test]
async fn a_vm_that_never_answers_ends_the_start_by_name() {
    let Some(real) = launcher() else { return };
    let dir = Scratch::new("vm-test");
    let fake = dir.0.join("container");
    // Lists nothing, and a `run` that waits as a stuck boot does.
    std::fs::write(
        &fake,
        "#!/bin/sh\ncase \"$1\" in list) echo '[]';; run) exec sleep 600;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let stuck = Launcher {
        vm: Vm {
            container: fake,
            ..real.vm.clone()
        },
        ..real
    };
    let began = Instant::now();
    let err = Chrome::launch(&stuck, policy(), CancellationToken::new())
        .await
        .err()
        .expect("a VM that never answers is no browser");
    assert!(
        format!("{err:#}").contains("did not answer within"),
        "{err:#}"
    );
    assert!(began.elapsed() < vm::BOOT_TIMEOUT + Duration::from_secs(10));
}

/// The pipe carries random bytes exactly, both ways, through a VM started
/// with the run's own flags (§12.2 item 4).
#[test]
fn the_pipe_carries_random_bytes_exactly() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let bytes: Vec<u8> = (0..4 << 20)
        .map(|i: u32| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    let mut child = container(vm)
        .args(probe_args(vm, &name(), |_| {}, &["cat"]))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let sent = bytes.clone();
    let writer = std::thread::spawn(move || {
        use std::io::Write;
        stdin.write_all(&sent).unwrap();
    });
    let mut back = Vec::new();
    std::io::Read::read_to_end(child.stdout.as_mut().unwrap(), &mut back).unwrap();
    writer.join().unwrap();
    child.wait().unwrap();
    assert!(
        back == bytes,
        "{} bytes back of {}",
        back.len(),
        bytes.len()
    );
}

/// Start condition 4 alone: given a network, the inside program refuses to
/// start the browser, by name; with the run's flags it starts and waits for
/// the outside's HELLO (the control).
#[test]
fn a_vm_with_a_network_device_is_refused_by_the_inside_program() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let run = |edit: fn(&mut Vec<String>)| {
        let inside = Inside {
            browser: "/bin/false".into(),
            args: vec![],
            probe: true,
            dictionaries: None,
        };
        let told = serde_json::to_string(&inside).unwrap();
        let mut args = probe_args(vm, &name(), edit, &[vm::INSIDE_PROGRAM]);
        let at = args
            .iter()
            .position(|a| a.starts_with(&format!("{}=", crate::browser::inside::INSIDE_ENV)))
            .unwrap();
        args[at] = format!("{}={told}", crate::browser::inside::INSIDE_ENV);
        let mut child = container(vm)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let began = Instant::now();
        // The boot, then the inside's own HELLO limit, with margin.
        while began.elapsed() < Duration::from_secs(30) {
            if let Some(status) = child.try_wait().unwrap() {
                let mut said = String::new();
                std::io::Read::read_to_string(child.stderr.as_mut().unwrap(), &mut said).unwrap();
                return Some((status.success(), said));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = child.kill();
        let _ = child.wait();
        None
    };
    let (ok, said) = run(with_a_network).expect("the inside program refuses at once");
    assert!(!ok && said.contains("start condition 4"), "{said}");
    // With the run's flags every condition holds, and it waits at the
    // handshake for an outside that never speaks, and ends there: shown by
    // what it said, so an exit for any other reason does not pass.
    let (ok, said) = run(|_| {}).expect("it reaches the handshake and ends there");
    assert!(
        !ok && !said.contains("start condition") && said.contains("HELLO"),
        "{said}"
    );
}

/// With `--network none` no address of the Mac answers from the VM: a
/// listener on every interface of the Mac is asked at each of its IPv4
/// addresses (its LAN, its tailnet, the VM gateway) and at loopback, and
/// the Mac's own names resolve to nothing. The same probe in a VM given a
/// network reaches each address but loopback, which there is the VM's own
/// (the control); for loopback the control is the Mac's own connection to
/// the same listener.
#[test]
fn the_vm_reaches_no_address_of_the_mac() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let listener = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || for _ in listener.incoming() {});
    // The VM gateway is how a networked VM reaches its Mac, and the Mac has
    // that address only while some networked VM runs. One is kept up for the
    // whole test, so the gateway is there to be probed.
    let gateway = "192.168.64.1";
    let keeper = name();
    let _deleted = Deleted(vm.container.clone(), vec![keeper.clone()]);
    let mut args = probe_args(vm, &keeper, with_a_network, &["sleep", "300"]);
    args.insert(1, "-d".into());
    args.retain(|a| a != "-i");
    let up = container(vm).args(args).output().unwrap();
    assert!(
        up.status.success(),
        "the VM that holds the gateway up did not start: {}",
        String::from_utf8_lossy(&up.stderr)
    );
    let began = Instant::now();
    let mut mine = mac_addresses();
    while !mine.iter().any(|a| a == gateway) && began.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(200));
        mine = mac_addresses();
    }
    assert!(
        mine.iter().any(|a| a == gateway),
        "no VM gateway among {mine:?}"
    );
    let host = String::from_utf8(
        Command::new("/bin/hostname")
            .arg("-s")
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();
    let probe = format!(
        "for h in {}; do (echo > /dev/tcp/$h/{port}) 2>/dev/null && echo \"REACHED $h\"; done; \
         for n in {host} {host}.local host.docker.internal host.container.internal; do \
           getent hosts $n >/dev/null && echo \"RESOLVED $n\"; done; true",
        mine.join(" ")
    );
    let reached = |edit: fn(&mut Vec<String>)| {
        let out = container(vm)
            .args(probe_args(vm, &name(), edit, &["bash", "-c", &probe]))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let walled = reached(|_| {});
    assert!(
        !walled.contains("REACHED") && !walled.contains("RESOLVED"),
        "{walled}"
    );
    let control = reached(with_a_network);
    let reached_lines: Vec<&str> = control.lines().collect();
    for address in mine.iter().filter(|a| !a.starts_with("127.")) {
        assert!(
            reached_lines.contains(&format!("REACHED {address}").as_str()),
            "the control did not reach {address}: {control}"
        );
    }
    // The VM's own loopback is not the Mac's, in either mode. No VM can
    // be the control for that, so the Mac is: the listener answers at its
    // own loopback after both probes, which is what makes "not reached"
    // mean the wall and not a listener that was never there.
    assert!(!control.contains("REACHED 127."), "{control}");
    for address in mine.iter().filter(|a| a.starts_with("127.")) {
        std::net::TcpStream::connect((address.as_str(), port))
            .unwrap_or_else(|e| panic!("the Mac's own {address}:{port} did not answer: {e}"));
    }
    assert!(
        mine.iter().any(|a| a.starts_with("127.")),
        "no loopback among {mine:?}"
    );
}

/// No file of the Mac is in the VM; the same read with its directory
/// shared by `-v` finds it (the control).
#[test]
fn the_vm_reads_no_file_of_the_mac() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let scratch = Scratch::new("canary");
    let dir = scratch.0.clone();
    let canary = dir.join("canary");
    std::fs::write(&canary, "the owner's file").unwrap();
    let path = canary.to_string_lossy().into_owned();
    let read = |share: bool| {
        let shared = dir.to_string_lossy().into_owned();
        let out = container(vm)
            .args(probe_args(
                vm,
                &name(),
                |a| {
                    if share {
                        let at = a.iter().position(|x| x == "--read-only").unwrap();
                        a.insert(at, format!("{shared}:{shared}"));
                        a.insert(at, "-v".into());
                    }
                },
                &["cat", &path],
            ))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(!read(false).contains("the owner's file"));
    assert!(
        read(true).contains("the owner's file"),
        "the control read nothing"
    );
}

/// Nothing of the client's environment is in the VM's: a variable set on
/// the `container` client itself, uncleared, is not in the guest's `env`,
/// and the same variable handed over with `-e` is (the control). The
/// launcher clears the client's environment besides (`Launcher::wall`), so
/// nothing `container` might forward by itself is there to forward.
#[test]
fn the_vm_has_nothing_of_the_clients_environment() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let env = |hand_over: bool| {
        let out = Command::new(&vm.container)
            .env("MECHA_TEST_CANARY", "the-owners")
            .env("SSH_AUTH_SOCK", "/tmp/the-owners.sock")
            .args(probe_args(
                vm,
                &name(),
                |a| {
                    if hand_over {
                        let at = a.iter().position(|x| x == "--read-only").unwrap();
                        a.insert(at, "MECHA_TEST_CANARY=the-owners".into());
                        a.insert(at, "-e".into());
                    }
                },
                &["env"],
            ))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let inherited = env(false);
    assert!(
        inherited.contains("PATH="),
        "env printed nothing: {inherited:?}"
    );
    assert!(!inherited.contains("the-owners"), "{inherited}");
    assert!(
        env(true).contains("the-owners"),
        "the control showed nothing"
    );
}

/// Condition 5 against its control: behind the inside program's filter a
/// vsock socket and an io_uring are refused; the same probes in the same
/// VM before the filter is installed succeed, so the check can fail.
#[test]
fn vsock_and_io_uring_are_refused_only_behind_the_filter() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let out = container(vm)
        .args(probe_args(
            vm,
            &name(),
            |_| {},
            &[vm::INSIDE_PROGRAM, "--report"],
        ))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{said} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains("unfiltered: vsock opens; io_uring opens"),
        "the control: {said}"
    );
    let filtered = said
        .lines()
        .find(|l| l.starts_with("filtered:"))
        .unwrap_or_default();
    assert!(
        filtered.contains("vsock refused") && filtered.contains("io_uring refused"),
        "{said}"
    );
}

/// Condition 6 alone: in a VM whose kernel allows no user namespace, the
/// inside program refuses to start the browser, by name, rather than run
/// Chromium without its own sandbox. The VM is made so as root, which drops
/// to the run's user before the inside program starts.
#[test]
fn a_vm_with_no_user_namespace_is_refused_by_the_inside_program() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let script = format!(
        "mount -o remount,rw /proc/sys && echo 0 > /proc/sys/user/max_user_namespaces \
         && exec setpriv --reuid 65534 --regid 65534 --clear-groups --inh-caps=-all {}",
        vm::INSIDE_PROGRAM
    );
    let args = probe_args(
        vm,
        &name(),
        |a| {
            let at = a.iter().position(|x| x == "--cap-drop").unwrap();
            a.drain(at..at + 2);
            let at = a.iter().position(|x| x == "--user").unwrap();
            a.splice(
                at..at + 2,
                [
                    "--user".to_string(),
                    "0:0".into(),
                    "--cap-add".into(),
                    "ALL".into(),
                ],
            );
        },
        &["sh", "-c", &script],
    );
    let out = container(vm)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(said.contains("start condition 6"), "{said}");
}

/// The policy's control (§12.2 item 8): the same Chrome in the same VM,
/// with its managed policy hidden, asks for its maker's hosts with no page
/// asking; `a_page_loads_through_the_vm_and_reaches_nothing_on_the_mac`
/// holds that with the policy it asks for none. Its requests are read from
/// its own net log, since with no network nothing answers them.
#[test]
fn without_its_policy_the_browser_asks_for_its_makers_hosts() {
    let Some(launcher) = launcher() else { return };
    let vm = &launcher.vm;
    let script = format!(
        "timeout 25 {} --headless=new --no-first-run --user-data-dir=/tmp/p \
         --log-net-log=/tmp/net.json about:blank >/dev/null 2>&1; cat /tmp/net.json",
        vm::BROWSER
    );
    let out = container(vm)
        .args(probe_args(
            vm,
            &name(),
            |a| {
                let at = a.iter().position(|x| x == "--read-only").unwrap();
                a.insert(at, "/etc/opt/chrome_for_testing:size=1m".into());
                a.insert(at, "--tmpfs".into());
            },
            &["sh", "-c", &script],
        ))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stdout);
    assert!(
        ["googleapis.com", "gvt1.com", "google.com"]
            .iter()
            .any(|h| log.contains(h)),
        "without its policy the browser asked for none of its maker's hosts ({} bytes of log)",
        log.len()
    );
}

/// The owner's live view of a browse in the VM (`browse::taking_over`).
#[tokio::test]
async fn the_owner_takes_over_a_browse_in_the_vm_and_hands_it_back() {
    use crate::tool::browse::taking_over::{check, TAKEN_PAGE};
    let Some(launcher) = launcher() else { return };
    let (port, _) = origin(TAKEN_PAGE).await;
    let address = format!("http://site.example:{port}/");
    check(launcher, policy(), &address).await;
}
