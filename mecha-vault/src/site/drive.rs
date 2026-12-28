//! A model's hand on a site opened to be read: the page as text, and a
//! closed set of acts on what the text names (docs/BROWSER-DESIGN.md §4).
//! How a page is read and acted on is mecha-core's own source, as the open
//! browser has it. What is here is what a signed-in site adds.
//!
//! - *Only a view opened to read is driven*, so the request rule holds.
//! - *Only the site's own pages are read or acted on.* The address is asked
//!   before an act and again after it, since an act may lead off the site.
//! - *The newest page is the one read*, as it is the one the owner sees.

use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};

use super::page::Page;
use super::view::View;

/// The most typed at once.
const MAX_TYPED: usize = 2000;

/// How long a press has to finish once what it sent is held.
const LET_UP: std::time::Duration = std::time::Duration::from_millis(300);

const OFF: &str = "it leads to a page that is not one of this site's own, which is not opened";

const LEAVING: &str = "(done. The page is waiting on the request held below, and can be read \
                       again once that is answered. Any other action drops it)";

/// One thing done to the page. A `reference` is from the last reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Read,
    Open {
        address: String,
    },
    Click {
        reference: String,
    },
    Type {
        reference: String,
        text: String,
        #[serde(default)]
        submit: bool,
    },
    Choose {
        reference: String,
        option: String,
    },
    Back,
    Ask {
        request: String,
    },
    Wait,
}

/// The page being driven, and whose tab it is.
#[derive(Default)]
pub(super) struct Driven(Option<(String, Page)>);

impl View {
    /// Does `step` and gives the page as it then is, in words. An act that
    /// could not be done is said above the page, which is there to go on from.
    pub async fn step(&self, step: &Step) -> Result<String> {
        self.refused()?;
        let mut driven = self.page().lock().await;
        let reads = self.reads.as_ref().expect("checked above");
        self.dropped(&reads.clear(&self.cdp).await);
        self.leave_a_blank().await?;
        let _acting = reads.acting(step);
        tokio::select! {
            done = self.act_and_read(step, &mut driven) => done,
            // A form's request is the page's own navigation. Chrome does not
            // describe the page while it is held, so nothing is waited for
            // but the end of the press, whose key or button is still down.
            _ = async {
                reads.leaving().await;
                tokio::time::sleep(LET_UP).await;
            } => {
                self.refused()?;
                Ok(LEAVING.into())
            }
        }
    }

    async fn act_and_read(&self, step: &Step, driven: &mut Driven) -> Result<String> {
        let tabs = self.tabs();
        // Back and an address are the ways off a page that is not the site's.
        match step {
            Step::Back => {}
            Step::Open { .. } => drop(self.tab(driven, self.top()?).await?),
            _ => drop(self.on_top(driven).await?),
        }
        let done = match (step, &mut driven.0) {
            (Step::Ask { .. } | Step::Wait, _) => bail!("that is for the reading"),
            (Step::Read, _) => Ok(()),
            (Step::Back, _) => {
                let page = self.tab(driven, self.top()?).await?;
                page.settled(self.act(&super::view::Hand::Back)).await
            }
            (_, None) => bail!("the site closed its page"),
            (Step::Open { address }, Some((_, page))) => match self.may_open(address) {
                true => page.goto(address).await,
                false => Err(anyhow::anyhow!(
                    "that address is not one of this site's own pages, so it was not opened"
                )),
            },
            (Step::Click { reference }, Some((_, page))) => page.click(reference).await,
            (
                Step::Type {
                    reference,
                    text,
                    submit,
                },
                Some((_, page)),
            ) => {
                ensure!(
                    text.chars().count() <= MAX_TYPED,
                    "that is too much to type at once"
                );
                page.type_text(reference, text, *submit).await
            }
            (Step::Choose { reference, option }, Some((_, page))) => {
                page.choose(reference, option).await
            }
        };
        self.opening(tabs).await;
        self.leave_a_blank().await?;
        let page = self.on_top(driven).await?;
        let reading = page.read().await?.render();
        // It may have gone on by itself between the two.
        self.driven().await?;
        self.refused()?;
        let off = self.reads.as_ref().is_some_and(|r| r.led_off());
        Ok(match done {
            Ok(()) if off => format!("(not done: {OFF})\n{reading}"),
            Ok(()) => reading,
            Err(why) => format!("(not done: {why:#})\n{reading}"),
        })
    }

    /// The newest page, if it is one of the site's own.
    async fn on_top<'a>(&self, driven: &'a mut Driven) -> Result<&'a mut Page> {
        let session = self.driven().await?;
        self.tab(driven, session).await
    }

    async fn tab<'a>(&self, driven: &'a mut Driven, session: String) -> Result<&'a mut Page> {
        if driven.0.as_ref().is_none_or(|(on, _)| *on != session) {
            driven.0 = Some((session.clone(), self.page_of(session).await?));
        }
        match &mut driven.0 {
            Some((_, page)) => Ok(page),
            None => bail!("the site closed its page"),
        }
    }
}
