//! Arrangements of finished calls. Only the prefix handed to the matcher
//! exists for it, including for maxima and absence. Nothing here runs a tool.
//!
//! Version 1 hashes compact UTF-8 JSON in declaration order with SHA-256.
//! Enum tags are snake_case. There are no maps or user-supplied strings.
//! Decode accepts up to 16 KiB, one to eight alternatives in precedence
//! order and one to six roles each. Roles are numbered from zero in each
//! alternative. Binding order can differ from the order of calls. Repeated
//! roles get separate slots. References point strictly backwards, so
//! there are no names to canonicalise or cycles to follow. A rule has at
//! most one shared entity, explicitly reused by
//! every role in its scope. The two values of a changed field must differ.
//!
//! There is no nesting. At most two slots can search past a locally valid
//! choice, bounding candidate visits at cubic in the call count (Linked needs
//! two choices and a scan for a witness). A limit on the *trace* would
//! change which value won or which success was last.

use super::concepts::{self, Kind, ToolShape};
use super::episodes::Refused;
use crate::message::{Block, Message};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

const VERSION: u8 = 1;
const MAX_RULES: usize = 8;
const MAX_ROLES: usize = 6;
const MAX_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    version: u8,
    alternatives: Vec<Rule>,
}

/// Only checked syntax can get an identity or be matched. Keep evidence,
/// names, judgements and support counts out of the wire type altogether.
#[derive(Clone, Debug)]
pub struct Pattern(Wire);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub scope: Scope,
    pub roles: Vec<Role>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Scope {
    Run,
    /// Keep every call mentioning the unique winner, including errors.
    MostShared {
        min_tools: u8,
    },
}

pub type Slot = u8;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub pick: Pick,
    pub outcome: Outcome,
    pub tool: Tool,
    pub order: Order,
    pub arity: Arity,
    pub relation: Relation,
    /// Leave empty only if no call qualifies. A later failure cannot
    /// turn a qualifying refusal into an absent one.
    pub optional: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pick {
    /// Commit even if a later slot then fails.
    #[default]
    First,
    Last,
    /// Earliest occurrence for which all remaining roles can bind.
    EarliestComplete,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    #[default]
    Success,
    Error,
    /// Requires a later success and excludes any earlier one in scope.
    ErrorBeforeFirstSuccess,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    /// Different from every tool bound so far. Only an explicit reference
    /// to an earlier slot can reuse its tool.
    #[default]
    Distinct,
    /// Aliases a tool, never the very same occurrence.
    Same(Slot),
    /// If the slot is absent, require one distinct tool among all
    /// maximum-arity successes. Several calls by that tool are fine.
    SameOrUniqueWidest(Slot),
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    #[default]
    Anywhere,
    Before(Slot),
    After(Slot),
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Arity {
    #[default]
    Any,
    AtLeast(u8),
    /// Compare actual input map sizes, including when testing an error.
    MaxSuccessful,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    #[default]
    Any,
    SharesValue(Slot),
    OneStringChange(Slot),
    /// Reference a OneStringChange slot. Its two values must both occur
    /// literally in this result, even when one is a substring of the other.
    MentionsChange(Slot),
}

impl Rule {
    fn valid(&self) -> bool {
        if !(1..=MAX_ROLES).contains(&self.roles.len())
            || matches!(self.scope, Scope::MostShared { min_tools: 0 })
            || self
                .roles
                .iter()
                .filter(|r| matches!(r.pick, Pick::EarliestComplete))
                .count()
                > 2
        {
            return false;
        }
        self.roles.iter().enumerate().all(|(i, role)| {
            let earlier = |s: Slot| self.roles[..i].get(usize::from(s));
            let tool = match role.tool {
                Tool::Distinct => true,
                Tool::Same(s) => earlier(s).is_some(),
                Tool::SameOrUniqueWidest(s) => earlier(s).is_some_and(|r| r.optional),
            };
            let order = match role.order {
                Order::Anywhere => true,
                Order::Before(s) | Order::After(s) => earlier(s).is_some(),
            };
            let relation = match role.relation {
                Relation::Any => true,
                Relation::SharesValue(s) | Relation::OneStringChange(s) => earlier(s).is_some(),
                Relation::MentionsChange(s) => {
                    earlier(s).is_some_and(|r| matches!(r.relation, Relation::OneStringChange(_)))
                }
            };
            tool && order && relation
        })
    }
}

impl Pattern {
    pub fn new(alternatives: Vec<Rule>) -> Option<Self> {
        if !(1..=MAX_RULES).contains(&alternatives.len()) || !alternatives.iter().all(Rule::valid) {
            return None;
        }
        Some(Self(Wire {
            version: VERSION,
            alternatives,
        }))
    }

    /// Unknown versions, operators, fields and dangling references refuse
    /// the whole pattern. Skipping an alternative would change precedence.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let wire: Wire = serde_json::from_slice(bytes).ok()?;
        if wire.version != VERSION {
            return None;
        }
        Self::new(wire.alternatives)
    }

    /// The checked rules, in precedence order, to read. A changed copy
    /// gets an identity only by going back through `new`.
    pub(crate) fn alternatives(&self) -> &[Rule] {
        &self.0.alternatives
    }

    pub fn canonical_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&self.0).expect("only fixed tags, small integers and booleans")
    }

    pub fn id(&self) -> [u8; 32] {
        Sha256::digest(self.canonical_bytes()).into()
    }

    pub fn bind(&self, calls: &[Call<'_>]) -> Option<Bindings> {
        self.0
            .alternatives
            .iter()
            .enumerate()
            .find_map(|(alternative, rule)| {
                let domain = Domain::new(rule.scope, calls)?;
                let mut slots = Vec::new();
                domain.bind(&rule.roles, &mut slots).then_some(Bindings {
                    alternative,
                    slots,
                    shared: domain.shared,
                })
            })
    }
}

/// Positions in the filtered result order, one per role. An absent optional
/// role still occupies its slot, so later references never shift.
#[derive(Debug, PartialEq, Eq)]
pub struct Bindings {
    pub alternative: usize,
    pub slots: Vec<Option<usize>>,
    pub shared: Option<String>,
}

pub struct Call<'a> {
    pub tool: &'a ToolShape,
    pub input: &'a Value,
    pub result: &'a str,
    pub is_error: bool,
    pub external: bool,
}

/// Pair by pending id, consuming it once, in result order. As in
/// concepts::extract, only known shapes count. The caller supplies
/// episodes::refused_by_harness (denied or staged name/input pairs).
/// The two transcript prefixes also apply without a trace.
pub fn calls<'a>(
    messages: &'a [Message],
    shapes: &'a [ToolShape],
    refused: &Refused,
) -> Vec<Call<'a>> {
    let shapes: BTreeMap<_, _> = shapes.iter().map(|t| (&t.name, t)).collect();
    let mut pending = BTreeMap::new();
    let mut finished = Vec::new();
    for message in messages {
        for block in &message.content {
            match block {
                Block::ToolUse { id, name, input } => {
                    pending.insert(id, (name, input));
                }
                Block::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let Some((name, input)) = pending.remove(tool_use_id) else {
                        continue;
                    };
                    let Some(&tool) = shapes.get(name) else {
                        continue;
                    };
                    if content.starts_with("Blocked by")
                        || content.starts_with("Denied by the user")
                        || refused.contains(&(name.clone(), input.to_string()))
                    {
                        continue;
                    }
                    finished.push(Call {
                        tool,
                        input,
                        result: content,
                        is_error: *is_error,
                        external: message
                            .tool_provenance
                            .get(tool_use_id)
                            .copied()
                            .unwrap_or(true),
                    });
                }
                _ => {}
            }
        }
    }
    finished
}

impl Call<'_> {
    fn arity(&self) -> usize {
        self.input.as_object().map_or(0, |o| o.len())
    }

    // Top-level values only. Even a single digit qualifies as a number,
    // while a string must occupy at least two bytes before comparison.
    fn values(&self) -> impl Iterator<Item = String> + '_ {
        self.input
            .as_object()
            .into_iter()
            .flat_map(|o| o.values())
            .filter_map(|v| match v {
                Value::Number(n) => Some(n.to_string()),
                Value::String(s) if s.len() >= 2 => Some(s.clone()),
                _ => None,
            })
    }
}

fn changed<'a>(a: &'a Value, b: &'a Value) -> Option<(&'a str, &'a str)> {
    let (a, b) = (a.as_object()?, b.as_object()?);
    if a.len() != b.len() {
        return None;
    }
    let mut pair = None;
    for (key, left) in a {
        let right = b.get(key)?;
        if left != right {
            let (one, other) = (left.as_str()?, right.as_str()?);
            if pair.is_some() || one.len() < 2 || other.len() < 2 {
                return None;
            }
            pair = Some((one, other));
        }
    }
    pair
}

fn most_shared(calls: &[Call<'_>], min_tools: u8) -> Option<String> {
    let mut tools = BTreeMap::<_, BTreeSet<_>>::new();
    for c in calls {
        for value in c.values() {
            tools.entry(value).or_default().insert(&c.tool.name);
        }
    }
    let max = tools.values().map(BTreeSet::len).max()?;
    if max < usize::from(min_tools) {
        return None;
    }
    let mut winners = tools.into_iter().filter(|(_, names)| names.len() == max);
    let (value, _) = winners.next()?;
    winners.next().is_none().then_some(value)
}

struct Domain<'a> {
    calls: &'a [Call<'a>],
    shared: Option<String>,
    positions: Vec<usize>,
    first_success: BTreeMap<&'a str, usize>,
    widest: Option<usize>,
    unique_widest: Option<&'a str>,
}

impl<'a> Domain<'a> {
    fn new(scope: Scope, calls: &'a [Call<'a>]) -> Option<Self> {
        let shared = match scope {
            Scope::Run => None,
            Scope::MostShared { min_tools } => Some(most_shared(calls, min_tools)?),
        };
        let mut positions = Vec::new();
        let mut first_success = BTreeMap::new();
        let mut widest = None;
        let mut tools = BTreeSet::new();
        for (at, c) in calls.iter().enumerate() {
            if shared
                .as_ref()
                .is_some_and(|v| !c.values().any(|s| s == *v))
            {
                continue;
            }
            positions.push(at);
            if !c.is_error {
                let name = c.tool.name.as_str();
                first_success.entry(name).or_insert(at);
                if widest < Some(c.arity()) {
                    widest = Some(c.arity());
                    tools.clear();
                }
                if widest == Some(c.arity()) {
                    tools.insert(name);
                }
            }
        }
        Some(Self {
            calls,
            shared,
            positions,
            first_success,
            widest,
            unique_widest: tools.first().copied().filter(|_| tools.len() == 1),
        })
    }

    fn qualifies(&self, role: Role, at: usize, slots: &[Option<usize>], roles: &[Role]) -> bool {
        let c = &self.calls[at];
        let name = c.tool.name.as_str();
        let position = |s: Slot| slots[usize::from(s)];
        let call = |s| position(s).map(|i| &self.calls[i]);
        let outcome = match role.outcome {
            Outcome::Success => !c.is_error,
            Outcome::Error => c.is_error,
            Outcome::ErrorBeforeFirstSuccess => {
                c.is_error
                    && self
                        .first_success
                        .get(name)
                        .is_some_and(|first| at < *first)
            }
        };
        let order = match role.order {
            Order::Anywhere => true,
            Order::Before(s) => position(s).is_some_and(|i| at < i),
            Order::After(s) => position(s).is_some_and(|i| at > i),
        };
        let arity = match role.arity {
            Arity::Any => true,
            Arity::AtLeast(n) => c.arity() >= usize::from(n),
            Arity::MaxSuccessful => Some(c.arity()) == self.widest,
        };
        if !outcome || !order || !arity || slots.contains(&Some(at)) {
            return false;
        }
        let distinct = || {
            slots
                .iter()
                .flatten()
                .all(|&i| self.calls[i].tool.name != name)
        };
        let tool = match role.tool {
            Tool::Distinct => distinct(),
            Tool::Same(s) => call(s).is_some_and(|other| other.tool.name == name),
            Tool::SameOrUniqueWidest(s) => match call(s) {
                Some(other) => other.tool.name == name,
                None => distinct() && self.unique_widest == Some(name),
            },
        };
        tool && match role.relation {
            Relation::Any => true,
            Relation::SharesValue(s) => {
                call(s).is_some_and(|other| c.values().any(|v| other.values().any(|w| v == w)))
            }
            Relation::OneStringChange(s) => {
                call(s).is_some_and(|other| changed(c.input, other.input).is_some())
            }
            Relation::MentionsChange(s) => {
                let Relation::OneStringChange(t) = roles[usize::from(s)].relation else {
                    return false;
                };
                call(s)
                    .zip(call(t))
                    .and_then(|(a, b)| changed(a.input, b.input))
                    .is_some_and(|(a, b)| c.result.contains(a) && c.result.contains(b))
            }
        }
    }

    fn bind(&self, roles: &[Role], slots: &mut Vec<Option<usize>>) -> bool {
        let Some(&role) = roles.get(slots.len()) else {
            return true;
        };
        let mut candidates = self.positions.iter();
        let mut found = false;
        loop {
            let next = match role.pick {
                Pick::Last => candidates.next_back(),
                Pick::First | Pick::EarliestComplete => candidates.next(),
            };
            let Some(&at) = next else { break };
            if !self.qualifies(role, at, slots, roles) {
                continue;
            }
            found = true;
            slots.push(Some(at));
            if self.bind(roles, slots) {
                return true;
            }
            slots.pop();
            if !matches!(role.pick, Pick::EarliestComplete) {
                return false;
            }
        }
        if role.optional && !found {
            slots.push(None);
            if self.bind(roles, slots) {
                return true;
            }
            slots.pop();
        }
        false
    }
}

/// Refusal, change, enabler, closer. Review of #877 caught a narrower
/// failed step and an error after success being taken for the reason a
/// change failed. Width constrains the refusal. The selected tool's first
/// success can itself be narrower.
pub fn bracket() -> Rule {
    Rule {
        scope: Scope::MostShared { min_tools: 2 },
        roles: vec![
            Role {
                outcome: Outcome::ErrorBeforeFirstSuccess,
                arity: Arity::MaxSuccessful,
                optional: true,
                ..Role::default()
            },
            Role {
                tool: Tool::SameOrUniqueWidest(0),
                ..Role::default()
            },
            Role {
                pick: Pick::Last,
                order: Order::Before(1),
                ..Role::default()
            },
            Role {
                pick: Pick::Last,
                order: Order::After(1),
                optional: true,
                ..Role::default()
            },
        ],
    }
}

/// Earliest second success, then earliest first, then earliest witness.
/// The witness may have arrived between the two successes.
pub fn linked() -> Rule {
    Rule {
        scope: Scope::Run,
        roles: vec![
            Role {
                pick: Pick::EarliestComplete,
                arity: Arity::AtLeast(2),
                ..Role::default()
            },
            Role {
                pick: Pick::EarliestComplete,
                tool: Tool::Same(0),
                order: Order::Before(0),
                relation: Relation::OneStringChange(0),
                ..Role::default()
            },
            Role {
                order: Order::Before(0),
                relation: Relation::MentionsChange(1),
                ..Role::default()
            },
        ],
    }
}

/// Project the winning bindings into the original evidence format. Quote
/// selection belongs here, never in the test for whether a role binds.
pub fn extract(
    session: &str,
    messages: &[Message],
    shapes: &[ToolShape],
    refused: &Refused,
) -> Option<concepts::Pattern> {
    let calls = calls(messages, shapes, refused);
    let hit = Pattern::new(vec![bracket(), linked()])?.bind(&calls)?;
    let slot = |s: usize| hit.slots[s].map(|i| &calls[i]);
    let change = slot(1)?;
    let mut excluded = BTreeSet::new();
    let (kind, end, mut external) = match hit.alternative {
        0 => {
            let shared = hit.shared?;
            let mut external = false;
            for c in &calls {
                if c.values().any(|v| v == shared) {
                    excluded.insert(&c.tool.name);
                    external |= c.external;
                }
            }
            // The quote window ends at this tool's first success *anywhere*,
            // even when its first success on the chosen thing came later.
            let end = calls
                .iter()
                .position(|c| !c.is_error && c.tool.name == change.tool.name)?;
            (Kind::Bracket, end, external)
        }
        1 => {
            excluded.extend([&change.tool.name, &slot(2)?.tool.name]);
            let external = hit.slots.iter().flatten().any(|&i| calls[i].external);
            (Kind::Linked, hit.slots[0]?, external)
        }
        _ => return None,
    };
    let mut reads: Vec<_> = calls[..end]
        .iter()
        .rev()
        .filter(|c| !c.is_error && !excluded.contains(&c.tool.name))
        .take(2)
        .collect();
    reads.reverse();
    if kind == Kind::Linked && change.result.trim() != slot(0)?.result.trim() {
        reads.insert(0, change);
    }
    external |= reads.iter().any(|c| c.external);
    Some(concepts::Pattern {
        session: session.into(),
        kind,
        change: change.tool.clone(),
        enabler: slot(2)?.tool.clone(),
        closer: hit
            .slots
            .get(3)
            .copied()
            .flatten()
            .map(|i| calls[i].tool.clone()),
        refused_with: slot(0).filter(|c| c.is_error).map(quote),
        read: reads
            .into_iter()
            .map(|c| format!("{} {} → {}", c.tool.name, c.input, quote(c)))
            .collect(),
        external,
        judged: None,
    })
}

fn quote(call: &Call<'_>) -> String {
    let text = call.result.trim();
    if text.len() <= 300 {
        text.to_owned()
    } else {
        format!("{}…", &text[..text.floor_char_boundary(300)])
    }
}
