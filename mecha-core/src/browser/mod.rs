//! The open browser a model drives through `browse`.
//!
//! - [`relay`] carries CDP and proxy connections over the wall's stdio.
//!   Linux uses bwrap; a Mac uses a Linux VM ([`vm`]). The program behind
//!   either wall is [`inside`].
//! - [`proxy`] vets every connection outside the wall. Chrome has no
//!   network of its own and only sees a loopback proxy inside.
//! - [`cdp`] speaks NUL-delimited JSON on stream 1. Chrome's debugging
//!   descriptors exist only inside the wall.
//! - [`page`] reads a page as quoted text and acts on its references.

pub mod cdp;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod chrome;
pub mod inside;
pub mod page;
pub mod proxy;
pub mod relay;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod vm;
#[cfg(all(test, target_os = "macos", feature = "macos-vm-tests"))]
mod vm_tests;
