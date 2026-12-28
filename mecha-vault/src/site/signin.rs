//! Signing in with a stored password (docs/BROWSER-DESIGN.md §5): what a
//! sign-in page has to fill, and the filling of it.
//!
//! - *What is read is read before anything is typed.* Once a page has been
//!   given a password or a code, nothing more is read of it: the next
//!   reading waits for another document.
//! - *A value goes into the element that was read*, in the document it was
//!   read in, and only if that document's origin is one the entry is for.
//!   The check and the typing are one step in the page, so nothing the page
//!   does comes between them, and nothing is sent to "whatever has focus".
//! - *Our script runs in a world of its own.* It shares the page's elements
//!   and none of its code, so a page cannot answer for it.
//!
//! Whoever chooses among what was read can choose wrongly, or be talked
//! into it. So a password goes into a password field and no other.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::view::{Hand, View};

/// The most of each kind that is read off a page, its frames with it.
const MOST: usize = 40;
/// The most frames that are looked into. How many there are is the page's
/// to say, and each costs two questions.
const FRAMES: usize = 30;

/// Whether a page shows a password field, in an open shadow root as well.
pub(super) const ASKS: &str = "(() => { const has = (r) => \
    [...r.querySelectorAll('input[type=password]')].some(i => i.getClientRects().length) || \
    [...r.querySelectorAll('*')].some(e => e.shadowRoot && has(e.shadowRoot)); \
    return has(document); })()";

/// Finds what can be filled and pressed, in the order it is on the page,
/// through open shadow roots too.
const FIND: &str = r#"(() => {
  const all = [];
  const walk = (root) => { for (const e of root.querySelectorAll('*')) { all.push(e); if (e.shadowRoot) walk(e.shadowRoot); } };
  walk(document);
  const seen = (e) => e.getClientRects().length > 0 && e.checkVisibility({visibilityProperty: true}) && !e.disabled;
  const cut = (s) => (s || '').replace(/\s+/g, ' ').trim().slice(0, 80);
  const kinds = ['text', 'email', 'tel', 'number', 'password'];
  const fields = all.filter(e => e.tagName === 'INPUT' && kinds.includes(e.type) && !e.readOnly && seen(e)).slice(0, MOST);
  const button = (e) => e.tagName === 'BUTTON' || e.getAttribute('role') === 'button'
    || (e.tagName === 'INPUT' && ['submit', 'button', 'image'].includes(e.type));
  // Links last, so a page of them does not push its buttons out.
  const presses = [...all.filter(button), ...all.filter(e => e.tagName === 'A' && e.href && !button(e))]
    .filter(seen).slice(0, MOST);
  globalThis.found = {fields, presses};
  return {
    origin: location.origin,
    title: cut(document.title),
    mail: /\b(check|open|look (?:in|at)) (?:your )?(?:e-?mail|mail|inbox)\b|\b(?:sent|emailed) (?:you )?(?:an? )?(?:sign.in )?(?:link|e-?mail)\b/i.test(document.body?.innerText || ''),
    fields: fields.map(e => ({
      kind: e.type,
      label: cut([...(e.labels || [])].map(l => l.innerText).join(' ') || e.getAttribute('aria-label')),
      hint: cut(e.placeholder),
      name: cut(e.name || e.id),
      autocomplete: cut(e.getAttribute('autocomplete')),
    })),
    presses: presses.map(e => cut(e.innerText || e.value || e.getAttribute('aria-label'))),
  };
})()"#;

const FILL: &str = r#"function (at, text, origins, secret) {
  const e = globalThis.found && globalThis.found.fields[at];
  if (!e || !e.isConnected) return 'it is not there any more';
  if (!origins.includes(location.origin)) return 'its page is not one the entry is for';
  if ((e.type === 'password') !== secret && secret !== null) return 'it is not that kind of field';
  e.focus();
  e.select();
  if (e.getRootNode().activeElement !== e || e.ownerDocument !== document) return 'it did not take the cursor';
  document.execCommand('insertText', false, text);
  return e.value === text ? '' : 'it did not take what was typed';
}"#;

/// `origins` is null when nothing was typed: following a link to the sign-in
/// is as free as the site's own hosts are.
const PRESS: &str = r#"function (at, origins) {
  const e = globalThis.found && globalThis.found.presses[at];
  if (!e || !e.isConnected) return 'it is not there any more';
  if (origins && !origins.includes(location.origin)) return 'its page is not one the entry is for';
  e.click();
  return '';
}"#;

/// What a page has to fill in and to press, as the page words it. Text from
/// outside: it is for a pass that can do nothing but choose among it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reading {
    pub title: String,
    pub fields: Vec<Field>,
    pub presses: Vec<Press>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Field {
    /// The origin of the page it is on, which a frame has of its own.
    pub origin: String,
    pub kind: String,
    pub label: String,
    pub hint: String,
    pub name: String,
    pub autocomplete: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Press {
    pub origin: String,
    pub text: String,
}

/// Which of what was read is what, by its place in the reading.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub name: Option<usize>,
    pub password: Option<usize>,
    pub code: Option<usize>,
    /// What is pressed at the end. None is the Enter key.
    pub press: Option<usize>,
}

impl Field {
    /// Whether its maker marked it so, in whatever case.
    pub(super) fn marked(&self, mark: &str) -> bool {
        let mut marks = self.autocomplete.split(' ');
        marks.any(|m| m.eq_ignore_ascii_case(mark))
    }
}

impl Reading {
    /// Where the login and the password go, by the marks a page's own maker
    /// puts on them. For the live view, where the owner sees what was filled
    /// in and sends it; what mecha signs in with is chosen by a pass.
    pub(crate) fn by_its_marks(&self) -> Form {
        let password = self
            .fields
            .iter()
            .position(|f| f.kind == "password" && !f.marked("new-password"));
        let named = |f: &Field| {
            let said = format!("{} {} {}", f.label, f.hint, f.name).to_lowercase();
            ["email", "e-mail", "user", "login"]
                .iter()
                .any(|w| said.contains(w))
        };
        let login = |f: &Field| {
            f.kind != "password"
                && !f.marked("one-time-code")
                && (f.marked("username") || f.marked("email") || f.kind == "email" || named(f))
        };
        // The one right before the password, where there is one: a search or
        // a newsletter above the form is not its login.
        let before = &self.fields[..password.unwrap_or(self.fields.len())];
        let name = match password {
            Some(_) => before.iter().rposition(login),
            None => before
                .iter()
                .position(|f| f.marked("username"))
                .or_else(|| before.iter().position(login)),
        };
        Form {
            name,
            password,
            ..Form::default()
        }
    }
}

/// What there is to fill in, and the only origins it may be typed at.
pub struct Values<'a> {
    pub origins: Vec<String>,
    pub name: &'a str,
    pub password: Option<&'a str>,
    pub code: Option<&'a str>,
}

/// One frame's script world, and how many of the reading's are in it.
struct World {
    context: Value,
    fields: usize,
    presses: usize,
}

/// A reading, held until it is filled.
pub(super) struct Read {
    session: String,
    document: String,
    worlds: Vec<World>,
}

/// What a view remembers of signing in.
#[derive(Default)]
pub(super) struct State {
    read: Option<Read>,
    /// The documents given a value, by the browser's own name for each.
    filled: Vec<String>,
    pressed: Option<u64>,
    mail: bool,
}

fn place_of(
    count: impl Fn(&World) -> usize,
    worlds: &[World],
    mut at: usize,
) -> Option<(&Value, usize)> {
    for world in worlds {
        if at < count(world) {
            return Some((&world.context, at));
        }
        at -= count(world);
    }
    None
}

impl View {
    pub(crate) fn pressed(&self) -> Option<u64> {
        self.signing().pressed
    }

    pub(crate) fn asks_for_mail(&self) -> bool {
        self.signing().mail
    }

    pub(crate) async fn open_link(&self, link: &str) -> Result<()> {
        let session = self.driven().await?;
        self.signing().read = None;
        let answer = self
            .ask(&session, "Page.navigate", json!({"url":link}))
            .await?;
        if answer.get("errorText").is_some() {
            bail!("the link did not open");
        }
        let document = self.frames(&session).await?.1;
        let mut state = self.signing();
        state.filled.push(document);
        if let Some(loader) = answer["loaderId"].as_str() {
            state.filled.push(loader.to_string());
        }
        Ok(())
    }

    /// Whether a password or a code was typed into any page of this view.
    pub(crate) fn was_given_a_secret(&self) -> bool {
        !self.signing().filled.is_empty()
    }

    /// The frames whose pages this tab's process has, the main one first,
    /// and the main one's document. A frame from another site is another
    /// process's and is not among them.
    async fn frames(&self, session: &str) -> Result<(Vec<String>, String)> {
        let tree = self.ask(session, "Page.getFrameTree", json!({})).await?;
        let mut waiting = vec![&tree["frameTree"]];
        let mut frames = Vec::new();
        while let Some(node) = waiting.pop() {
            if let Some(id) = node["frame"]["id"].as_str() {
                frames.push(id.to_string());
            }
            waiting.extend(node["childFrames"].as_array().into_iter().flatten().rev());
        }
        let document = tree["frameTree"]["frame"]["loaderId"].as_str();
        Ok((frames, document.unwrap_or_default().to_string()))
    }

    async fn world(&self, session: &str, frame: &str) -> Result<Value> {
        let made = self
            .ask(
                session,
                "Page.createIsolatedWorld",
                json!({"frameId": frame, "worldName": "mecha-vault"}),
            )
            .await?;
        Ok(made["executionContextId"].clone())
    }

    /// Whether a frame of the page asks for a password. One that cannot be
    /// asked is taken to: it is never a reason to say "signed in".
    pub(super) async fn a_frame_asks_for_a_password(&self, session: &str) -> Result<bool> {
        let (frames, _) = self.frames(session).await?;
        if frames.len() > FRAMES {
            return Ok(true);
        }
        for frame in frames.iter().skip(1) {
            let asked = async {
                let context = self.world(session, frame).await?;
                let params = json!({"expression": ASKS, "contextId": context});
                self.ask(session, "Runtime.evaluate", params).await
            };
            let none = asked
                .await
                .is_ok_and(|a| a["result"]["value"] == json!(false));
            if !none {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What the page on top has to fill in. Refused on a page that has been
    /// given a value.
    pub async fn read_sign_in(&self) -> Result<Reading> {
        // A reading that fails leaves none, and not the one before it.
        self.signing().read = None;
        let session = self.driven().await?;
        let (frames, document) = self.frames(&session).await?;
        if document.is_empty() {
            bail!("the page did not say which it is");
        }
        if self.signing().filled.contains(&document) {
            bail!("this page has been filled in, and is not read again");
        }
        let mut reading = Reading {
            title: String::new(),
            fields: Vec::new(),
            presses: Vec::new(),
        };
        let mut worlds = Vec::new();
        for (nth, frame) in frames.iter().take(FRAMES).enumerate() {
            let found = async {
                let context = self.world(&session, frame).await?;
                let find = FIND.replace("MOST", &MOST.to_string());
                let params =
                    json!({"expression": find, "contextId": context, "returnByValue": true});
                let said = self.ask(&session, "Runtime.evaluate", params).await?;
                anyhow::Ok((context, said["result"]["value"].clone()))
            };
            let (context, found) = match found.await {
                Ok(found) => found,
                // A frame may go while it is asked, and the page may not.
                Err(_) if nth > 0 => continue,
                Err(e) => return Err(e),
            };
            let text = |v: &Value| v.as_str().unwrap_or_default().chars().take(80).collect();
            let list = |v: &Value, had: usize| {
                let mut list = v.as_array().cloned().unwrap_or_default();
                list.truncate(MOST - had);
                list
            };
            let origin: String = found["origin"].as_str().unwrap_or_default().to_string();
            if nth == 0 {
                self.signing().mail = found["mail"] == true;
                reading.title = text(&found["title"]);
            }
            let (fields, presses) = (
                list(&found["fields"], reading.fields.len()),
                list(&found["presses"], reading.presses.len()),
            );
            worlds.push(World {
                context,
                fields: fields.len(),
                presses: presses.len(),
            });
            reading.fields.extend(fields.iter().map(|f| Field {
                origin: origin.clone(),
                kind: text(&f["kind"]),
                label: text(&f["label"]),
                hint: text(&f["hint"]),
                name: text(&f["name"]),
                autocomplete: text(&f["autocomplete"]),
            }));
            reading.presses.extend(presses.iter().map(|p| Press {
                origin: origin.clone(),
                text: text(p),
            }));
        }
        self.signing().read = Some(Read {
            session,
            document,
            worlds,
        });
        Ok(reading)
    }

    /// Fills in what was last read, once, and sends it. With nothing to fill
    /// in, what was chosen is only pressed.
    pub async fn fill(&self, form: &Form, values: &Values<'_>) -> Result<()> {
        self.put(form, values, true).await
    }

    /// Fills in what was last read, once. What is `send`ing it is the button,
    /// or the Enter key; without it that is left to whoever is watching.
    pub(crate) async fn put(&self, form: &Form, values: &Values<'_>, send: bool) -> Result<()> {
        let read = self.signing().read.take();
        let read = read.context("the page has not been read")?;
        if self.driven().await? != read.session
            || self.frames(&read.session).await?.1 != read.document
        {
            bail!("the page has changed since it was read");
        }
        let mut typing = Vec::new();
        for (what, at, value, secret) in [
            ("name", form.name, Some(values.name), json!(false)),
            ("password", form.password, values.password, json!(true)),
            // Some sites hide the code as it is typed.
            ("code", form.code, values.code, Value::Null),
        ] {
            let Some(at) = at else { continue };
            let value = value.with_context(|| format!("there is no {what} to give this site"))?;
            let (context, at) = place_of(|w| w.fields, &read.worlds, at)
                .with_context(|| format!("no field was read there for the {what}"))?;
            typing.push((what, context, at, value, secret));
        }
        if typing.is_empty() && form.press.is_none() {
            bail!("there is nothing to fill in");
        }
        let press = match form.press {
            None => None,
            Some(at) => Some(
                place_of(|w| w.presses, &read.worlds, at).context("no button was read there")?,
            ),
        };
        // Before the first key, so a failure half way leaves it unread too.
        // The account's name alone is no secret, and many sites ask for the
        // password next on the very same page.
        if form.password.or(form.code).is_some() {
            self.signing().filled.push(read.document);
        }
        let pressed_at = (!typing.is_empty()).then_some(&values.origins);
        for (what, context, at, value, secret) in typing {
            let args = json!([
                {"value": at}, {"value": value}, {"value": values.origins}, {"value": secret},
            ]);
            self.run(&read.session, FILL, context, args)
                .await
                .with_context(|| format!("the {what} was not filled in"))?;
        }
        if !send {
            return Ok(());
        }
        self.signing().pressed = Some(crate::service::unix_now());
        match press {
            Some((context, at)) => {
                self.run(
                    &read.session,
                    PRESS,
                    context,
                    json!([{"value": at}, {"value": pressed_at}]),
                )
                .await
            }
            None => {
                let key = "Enter".to_string();
                self.act(&Hand::Key { key }).await
            }
        }
        .context("the form was not sent")
    }

    /// Runs one of ours, which says what went wrong, or nothing.
    async fn run(&self, session: &str, script: &str, context: &Value, args: Value) -> Result<()> {
        let params = json!({
            "functionDeclaration": script, "executionContextId": context,
            "arguments": args, "returnByValue": true,
        });
        // The browser's own words could hold what was typed.
        let said = self.ask(session, "Runtime.callFunctionOn", params).await;
        let said = said.map_err(|_| anyhow::anyhow!("the page went away"))?;
        match said["result"]["value"].as_str() {
            Some("") => Ok(()),
            Some(why) => bail!("{why}"),
            None => bail!("the page did not answer"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_found_by_the_marks_its_page_puts_on_it() {
        let field = |kind: &str, label: &str, autocomplete: &str| Field {
            origin: String::new(),
            kind: kind.into(),
            label: label.into(),
            hint: String::new(),
            name: String::new(),
            autocomplete: autocomplete.into(),
        };
        let chosen = |fields: Vec<Field>| {
            let reading = Reading {
                title: String::new(),
                fields,
                presses: Vec::new(),
            };
            let form = reading.by_its_marks();
            assert_eq!((form.code, form.press), (None, None));
            (form.name, form.password)
        };
        let password = || field("password", "Password", "current-password");
        let news = || field("email", "Our newsletter", "email");
        let login = || field("text", "Email address*", "");
        assert_eq!(chosen(vec![login(), password()]), (Some(0), Some(1)));
        assert_eq!(
            chosen(vec![news(), login(), password()]),
            (Some(1), Some(2))
        );
        // In two steps: the name, and then the password alone.
        assert_eq!(
            chosen(vec![news(), field("text", "", "username")]),
            (Some(1), None)
        );
        assert_eq!(chosen(vec![password()]), (None, Some(0)));
        // Not where one is made up, nor where a code goes.
        assert_eq!(
            chosen(vec![field("password", "", "New-Password")]),
            (None, None)
        );
        assert_eq!(
            chosen(vec![field("text", "Login code", "one-time-code")]),
            (None, None)
        );
    }

    /// A place in the reading is found in the frame it was read in.
    #[test]
    fn a_choice_lands_in_the_frame_it_was_read_in() {
        let world = |context: u64, fields, presses| World {
            context: json!(context),
            fields,
            presses,
        };
        let worlds = [world(1, 2, 0), world(2, 0, 1), world(3, 1, 2)];
        let field = |at| place_of(|w| w.fields, &worlds, at).map(|(c, at)| (c.clone(), at));
        let press = |at| place_of(|w| w.presses, &worlds, at).map(|(c, at)| (c.clone(), at));
        assert_eq!(field(0), Some((json!(1), 0)));
        assert_eq!(field(1), Some((json!(1), 1)));
        assert_eq!(field(2), Some((json!(3), 0)));
        assert_eq!(field(3), None);
        assert_eq!(press(0), Some((json!(2), 0)));
        assert_eq!(press(2), Some((json!(3), 1)));
        assert_eq!(press(3), None);
        assert!(place_of(|w| w.fields, &[], 0).is_none());
    }
}
