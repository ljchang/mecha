//! Holds one VM for one site session on a Mac
//! (docs/SITE-SESSIONS-DESIGN.md §3), and is the vault's own child.
//!
//! `mecha-vault-vm <kernel> <system disk> <browser disk> <site's disk>`
//! `mecha-vault-vm <kernel> <system disk> <zip> <empty disk> <zip's bytes>`
//!
//! The second is the same VM with other work: it unpacks a build of Chrome
//! onto the empty disk (`disk/init.rs`) and starts no browser.
//!
//! Its standard input and output are the VM's second console, the one way
//! in and out; the first is the kernel's log, on standard error. The
//! devices named here are the whole of what the VM has: no network, no
//! socket, no shared folder. It ends when the VM does, and the VM ends when
//! it does, however it ends. It also ends when its parent does, so that a
//! vault that was killed leaves no browser behind.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("mecha-vault-vm holds a VM on a Mac; there is nothing for it to do here");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    mac::main()
}

#[cfg(target_os = "macos")]
mod mac {
    use std::time::Duration;

    use block2::RcBlock;
    use dispatch2::DispatchQueue;
    use objc2::rc::Retained;
    use objc2::AnyThread;
    use objc2_foundation::{NSArray, NSError, NSFileHandle, NSString, NSURL};
    use objc2_virtualization::*;

    const CPUS: usize = 2;
    const MEMORY: u64 = 1 << 30;
    /// The system disk is the root, read-only, and its `/init` is the first
    /// program. A kernel that panics halts: restarting (`panic=-1`) boots the
    /// same VM again, for ever, and a halted one is ended by the vault's
    /// limits.
    const COMMAND_LINE: &str =
        "console=hvc0 loglevel=4 root=/dev/vda ro rootfstype=erofs init=/init panic=0";

    fn fail(code: i32, why: impl std::fmt::Display) -> ! {
        eprintln!("mecha-vault-vm: {why}");
        std::process::exit(code)
    }

    fn reason(e: &NSError) -> String {
        e.localizedFailureReason()
            .unwrap_or_else(|| e.localizedDescription())
            .to_string()
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let (disks, told) = match args.len() {
            4 => (&args[..], String::new()),
            // A number and nothing else, since it goes on the kernel's
            // command line.
            5 => match args[4].parse::<u64>() {
                Ok(bytes) => (&args[..4], format!(" -- unpack {bytes}")),
                Err(_) => fail(2, "the zip's length is not a number"),
            },
            _ => fail(
                2,
                "it takes a kernel, the system disk, the browser's disk and the site's disk",
            ),
        };
        let [kernel, system, browser, site] = disks else {
            unreachable!("four, by the match above")
        };
        // SAFETY: reads the parent's id, and cannot fail.
        let parent = unsafe { libc::getppid() };
        // Already launchd's, so the vault died before this line and there is
        // no parent left to watch.
        if parent == 1 {
            fail(5, "the vault that started this is gone");
        }
        let url = |path: &str| NSURL::fileURLWithPath(&NSString::from_str(path));
        // SAFETY: each call is Apple's documented one for a configuration
        // built and started on the main thread, and every object is held by
        // `Retained` for as long as it is used. The VM belongs to the main
        // queue, and is only ever asked there.
        unsafe {
            let config = VZVirtualMachineConfiguration::new();
            config.setCPUCount(CPUS);
            config.setMemorySize(MEMORY);
            let loader =
                VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &url(kernel));
            loader.setCommandLine(&NSString::from_str(&format!("{COMMAND_LINE}{told}")));
            config.setBootLoader(Some(&loader));

            let console = |read: Option<&NSFileHandle>,
                           write: &NSFileHandle|
             -> Retained<VZSerialPortConfiguration> {
                let port = VZVirtioConsoleDeviceSerialPortConfiguration::new();
                let ends = VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                    VZFileHandleSerialPortAttachment::alloc(),
                    read,
                    Some(write),
                );
                port.setAttachment(Some(&ends));
                Retained::into_super(port)
            };
            config.setSerialPorts(&NSArray::from_retained_slice(&[
                console(None, &NSFileHandle::fileHandleWithStandardError()),
                console(
                    Some(&NSFileHandle::fileHandleWithStandardInput()),
                    &NSFileHandle::fileHandleWithStandardOutput(),
                ),
            ]));
            config.setEntropyDevices(&NSArray::from_retained_slice(&[Retained::into_super(
                VZVirtioEntropyDeviceConfiguration::new(),
            )]));
            let disk = |path: &str, read_only: bool| -> Retained<VZStorageDeviceConfiguration> {
                let image = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                    VZDiskImageStorageDeviceAttachment::alloc(),
                    &url(path),
                    read_only,
                )
                .unwrap_or_else(|e| fail(2, format_args!("the disk {path}: {}", reason(&e))));
                Retained::into_super(VZVirtioBlockDeviceConfiguration::initWithAttachment(
                    VZVirtioBlockDeviceConfiguration::alloc(),
                    &image,
                ))
            };
            config.setStorageDevices(&NSArray::from_retained_slice(&[
                disk(system, true),
                disk(browser, true),
                disk(site, false),
            ]));
            // Said by the configuration itself, so that a default Apple adds
            // later is a refusal and not a way out nobody asked for.
            let others = [
                ("network", config.networkDevices().len()),
                ("socket", config.socketDevices().len()),
                ("shared folder", config.directorySharingDevices().len()),
            ];
            if let Some((what, n)) = others.into_iter().find(|(_, n)| *n != 0) {
                fail(2, format_args!("the VM would have {n} {what} device(s)"));
            }
            if let Err(e) = config.validateWithError() {
                fail(
                    2,
                    format_args!("the VM cannot be made here: {}", reason(&e)),
                );
            }

            let vm = VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &config);
            vm.startWithCompletionHandler(&RcBlock::new(|e: *mut NSError| {
                if let Some(e) = e.as_ref() {
                    fail(3, format_args!("the VM did not start: {}", reason(e)));
                }
            }));
            // Never freed: the process is the VM's whole life. An address and
            // not a reference, because only the main queue may use it.
            let vm = Retained::into_raw(vm) as usize;
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(50));
                if libc::getppid() != parent {
                    std::process::exit(5);
                }
                DispatchQueue::main().exec_async(move || {
                    match (*(vm as *const VZVirtualMachine)).state() {
                        VZVirtualMachineState::Stopped => std::process::exit(0),
                        VZVirtualMachineState::Error => fail(4, "the VM ended in an error"),
                        _ => {}
                    }
                });
            });
            dispatch2::dispatch_main()
        }
    }
}
