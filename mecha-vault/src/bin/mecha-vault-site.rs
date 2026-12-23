//! One site's browser on Linux: an instance of
//! `mecha-vault-site@.service`, started by systemd for one connection of the
//! vault's (docs/SITE-SESSIONS-DESIGN.md §3.3). Everything it does is
//! `mecha_vault::site::linux::inside`.

#[cfg(target_os = "linux")]
fn main() {
    match mecha_vault::site::linux::inside() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("mecha-vault-site: {e:#}");
            std::process::exit(2);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("mecha-vault-site is a systemd unit's; there is nothing for it to do here");
    std::process::exit(2);
}
