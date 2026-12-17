//! The inside program, as the browser's image builds it on a Mac: the same
//! `relay` and `inside` modules mecha-core compiles, and nothing else of it.

#![allow(dead_code)]

mod inside;
mod relay;

#[tokio::main]
async fn main() {
    // `--report` starts no browser and opens nothing: it says what the
    // vsock and io_uring probes find before and after the filter, for the
    // test that holds condition 5 against its control
    // (`tests/browser_macos_vm.rs`).
    if std::env::args().nth(1).as_deref() == Some("--report") {
        report();
        return;
    }
    match inside::run_inside().await {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("mecha-browser-inside: {e:#}");
            std::process::exit(2);
        }
    }
}

fn report() {
    let line = |when: &str| {
        let said = |refused: Option<i32>| refused.map_or("opens".to_string(), |e| format!("refused {e}"));
        println!(
            "{when}: vsock {}; io_uring {}",
            said(inside::socket_refused(libc::AF_VSOCK)),
            said(inside::ring_refused())
        );
    };
    line("unfiltered");
    if let Err(e) = inside::install_filter() {
        println!("filter: {e:#}");
        std::process::exit(2);
    }
    line("filtered");
}
