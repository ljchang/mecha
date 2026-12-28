//! The mark a site session's two tools carry, and the interlock's one
//! exemption with it (`docs/BROWSER-DESIGN.md` §8).
//!
//! **Earned in code.** A mark is made only inside `tool/`, and is read off
//! the instance in the registry, never off a name: a `[[subagents]]` profile
//! or an MCP server's tool called `browse_site` has none. A wrapper that does
//! not hand it on has none either, and is refused as any other tool is.

/// Which of the two a tool is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteBound(Part);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Driver,
    Parent,
}

impl SiteBound {
    /// The tool reaches one site and sends nothing itself. The vault alone
    /// sends the request or kind the owner signed. Its run is not stopped for holding what that site
    /// showed it, as long as it is the only tool the run has.
    pub(super) const DRIVER: SiteBound = SiteBound(Part::Driver);
    /// `browse_site`: judged on what the conversation holds without it, and
    /// not on the private pages it is about to bring back.
    pub(super) const PARENT: SiteBound = SiteBound(Part::Parent);

    pub(crate) fn is_driver(self) -> bool {
        self.0 == Part::Driver
    }

    pub(crate) fn is_parent(self) -> bool {
        self.0 == Part::Parent
    }
}
