//! A browser a model drives (`BROWSER-DESIGN.md`). Built in steps; what is
//! here so far is the boundary every later piece stands behind:
//!
//! - [`proxy`]: the one way out. The browser resolves nothing itself and
//!   sends every connection to a forward proxy that vets where it goes.
//! - [`chrome`]: the browser itself, started in a jail with no network of
//!   its own, its one way out a socket to that proxy.
//! - [`cdp`]: the wire it is driven over, a pipe and never a port.
//! - [`page`]: a page as a model reads it, as text with references, and
//!   the closed set of actions on what a reading names.
//!
//! Nothing here is reachable from a run yet. There is no tool, and no
//! feature switches one on.

pub mod cdp;
#[cfg(target_os = "linux")]
pub mod chrome;
pub mod page;
pub mod proxy;
