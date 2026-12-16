//! A browser a model drives (`BROWSER-DESIGN.md`). Built in steps; what is
//! here so far is the boundary every later piece stands behind:
//!
//! - [`proxy`]: the one way out. The browser resolves nothing itself and
//!   sends every connection to a forward proxy that vets where it goes.
//!
//! Nothing here is reachable from a run yet. There is no tool, and no
//! feature switches one on.

pub mod proxy;
