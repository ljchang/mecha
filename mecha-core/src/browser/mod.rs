//! The open browser a model drives through `browse`.
//!
//! - [`relay`] carries CDP and proxy connections over the wall's stdio.
//!   Linux uses bwrap. The same inside program can run in a Linux VM.
//! - [`proxy`] vets every connection outside the wall. Chrome has no
//!   network of its own and only sees a loopback proxy inside.
//! - [`cdp`] speaks NUL-delimited JSON on stream 1. Chrome's debugging
//!   descriptors exist only inside the wall.
//! - [`page`] reads a page as quoted text and acts on its references.

pub mod cdp;
#[cfg(target_os = "linux")]
pub mod chrome;
pub mod page;
pub mod proxy;
pub mod relay;
