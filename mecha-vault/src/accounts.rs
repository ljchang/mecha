//! The local accounts, as a Mac's directory lists them: which hold a uid,
//! read whole or refused. The service asks it of its own uid at every start,
//! and the client of the uid that answers at the vault's socket
//! (`VAULT-DESIGN.md` §12.2).

/// The vault's uid names one account and no other. The installer picks a
/// free id once; Apple ships system accounts in the same range (`_oahd` is
/// 441), and an update that put one on this uid would make it the same
/// principal to the kernel, able to read the key (`VAULT-DESIGN.md` §12.2).
/// Asked at every start, so it holds after the update as well.
///
/// The read must list the uid's own account: none found is a refusal, not
/// a free id. That is what shows the directory was read and not the flat
/// `/etc/passwd` alone, which holds `root`, `nobody` and the accounts
/// Apple ships (measured, macOS 27.2.1) and none made since: the vault's
/// account, which `dscl` made, and the owner's exist only in the
/// directory, so a read without it finds no account and refuses.
pub fn uid_is_one_account(uid: u32) -> Result<(), String> {
    let names = accounts_with_uid(uid)?;
    match names.len() {
        1 => Ok(()),
        0 => Err(format!("no account has uid {uid}, the vault's")),
        _ => Err(format!(
            "uid {uid}, the vault's, is shared by {}; each could read the vault's key",
            names.join(", ")
        )),
    }
}

/// [`uid_is_one_account`], and that account is `name`. Asked where the
/// name is known, the vault's own: an account Apple shipped onto the
/// vault's uid, read from the flat file while the directory answered
/// nothing, is one account at the uid and is not the vault, so the count
/// alone would pass it. The vault's account is in the directory only, so
/// finding it by name is what shows the directory was read.
pub fn uid_is_only(uid: u32, name: &str) -> Result<(), String> {
    let names = accounts_with_uid(uid)?;
    match names.as_slice() {
        [one] if one == name => Ok(()),
        [] => Err(format!("no account has uid {uid}, `{name}`'s")),
        _ => Err(format!(
            "uid {uid} is held by {}, not by `{name}` alone; each could read the vault's key",
            names.join(", ")
        )),
    }
}

/// Every account the directory lists with `uid`, by name. A read that
/// ends in an error, or that does not list `root` and `nobody`, is not the
/// whole directory, and a check over part of it would pass by reading
/// nothing: refused, by name.
pub fn accounts_with_uid(uid: u32) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let (mut root, mut nobody) = (false, false);
    let mut failed = None;
    // SAFETY: the enumeration is this thread's alone (the start runs
    // before any other thread), each entry is read before the next call,
    // and the enumeration is closed after. errno is this thread's.
    unsafe {
        libc::setpwent();
        loop {
            *libc::__error() = 0;
            let entry = libc::getpwent();
            if entry.is_null() {
                let errno = *libc::__error();
                if errno != 0 {
                    failed = Some(std::io::Error::from_raw_os_error(errno));
                }
                break;
            }
            match std::ffi::CStr::from_ptr((*entry).pw_name).to_bytes() {
                b"root" => root = true,
                b"nobody" => nobody = true,
                _ => {}
            }
            if (*entry).pw_uid == uid {
                names.push(
                    std::ffi::CStr::from_ptr((*entry).pw_name)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
        libc::endpwent();
    }
    if let Some(e) = failed {
        return Err(format!(
            "the accounts could not all be read ({e}), so a uid shared with the vault's could not be ruled out"
        ));
    }
    if !(root && nobody) {
        return Err(
            "the accounts read did not include root and nobody, so the list is not the whole directory and a uid shared with the vault's could not be ruled out"
                .into(),
        );
    }
    names.sort();
    names.dedup();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This user's uid is one account's; root's, on a Mac, is also only
    /// root's. A uid nobody has is refused, not taken as free.
    #[test]
    fn a_uid_is_taken_only_when_one_account_has_it() {
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        assert_eq!(uid_is_one_account(me), Ok(()));
        assert_eq!(accounts_with_uid(0), Ok(vec!["root".to_string()]));
        let err = uid_is_one_account(4_000_000_000).unwrap_err();
        assert!(err.contains("no account"), "{err}");
        // By name: root's uid is root's, and one account under another
        // name is refused, as is a uid nobody has.
        assert_eq!(uid_is_only(0, "root"), Ok(()));
        let err = uid_is_only(0, "_mechavault").unwrap_err();
        assert!(
            err.contains("held by root, not by `_mechavault` alone"),
            "{err}"
        );
        let err = uid_is_only(4_000_000_000, "_mechavault").unwrap_err();
        assert!(err.contains("no account"), "{err}");
    }
}
