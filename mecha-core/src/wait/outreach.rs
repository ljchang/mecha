//! The task owns the claim. Only the mail evidence and decisions are per request.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Outreach {
    pub item: String,
    pub request: String,
    pub draft: String,
    pub name: String,
    pub reply: Reply,
    pub since: DateTime<Utc>,
    pub deadline: DateTime<Utc>,
    pub checked: Option<Check>,
    pub problems: u8,
    pub without: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder: Option<String>,
    #[serde(default)]
    pub nudged: bool,
    pub question: Option<String>,
}

impl Outreach {
    pub fn poll(&self) -> bool {
        self.reply.watching() && !self.without
    }
    pub fn silent(&self) -> bool {
        self.poll() && self.reply.answer.is_none()
    }
    pub fn unread(&self) -> bool {
        self.checked
            .as_ref()
            .is_none_or(|c| c.result == ResultOfCheck::CannotCheck)
    }
    fn ask(&self, now: DateTime<Utc>) -> bool {
        self.silent()
            && (self.reminder.is_none() || self.nudged)
            && (self.deadline <= now || self.problems >= PROBLEM_CHECKS)
    }
}

fn names(list: &[&str]) -> String {
    match list.split_last() {
        None => String::new(),
        Some((one, [])) => one.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

pub(crate) fn people_line<'a>(
    rows: impl Iterator<Item = (&'a str, bool)>,
    since: Option<String>,
) -> String {
    let mut done = vec![];
    let mut waiting = vec![];
    for (label, answered) in rows {
        if answered {
            done.push(label)
        } else {
            waiting.push(label)
        }
    }
    let mut line = String::new();
    if !done.is_empty() {
        line = format!("{} answered.", names(&done));
    }
    if !waiting.is_empty() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&format!("Waiting for {}", names(&waiting)));
        if let Some(day) = since.filter(|_| done.is_empty()) {
            line.push_str(&format!(" since {day}"));
        } else {
            line.push('.');
        }
    }
    line
}

impl Wait {
    pub fn planned(&self) -> bool {
        self.kind == Kind::Reply && !self.outreach.is_empty()
    }

    pub fn name_request(&mut self, name: &str) {
        if let Some(e) = self.outreach.first_mut() {
            e.name = name.into();
        }
    }

    /// `None` once there is nobody left to name, so each reader falls back
    /// to its own words.
    pub fn people(&self) -> Option<String> {
        if !self.planned() {
            return None;
        }
        {
            let mut line = people_line(
                self.outreach
                    .iter()
                    .filter(|e| e.poll())
                    .map(|e| (e.name.as_str(), e.reply.answer.is_some())),
                self.outreach.first().map(|e| e.reply.weekday(self.since)),
            );
            for e in self
                .outreach
                .iter()
                .filter(|e| !e.without && !e.reply.watching())
            {
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(&format!("Check the request to {}.", e.name));
            }
            (!line.is_empty()).then_some(line)
        }
    }

    pub(super) fn summarize(&mut self) {
        if let Some(first) = self
            .outreach
            .iter()
            .filter(|e| e.silent())
            .min_by_key(|e| e.deadline)
        {
            self.what.clone_from(&first.draft);
            self.deadline = first.deadline;
            self.since = self
                .outreach
                .iter()
                .filter(|e| e.silent())
                .map(|e| e.since)
                .min()
                .unwrap_or(first.since);
        }
    }

    pub(super) fn wake_limit(&self) -> u8 {
        MAX_WAKES.max(self.outreach.len().min(12) as u8)
    }

    pub(super) fn append_request(&mut self, mut next: Wait) -> Result<()> {
        ensure!(
            self.planned() && next.planned() && self.session == next.session && self.open(),
            "This task already has an open wait."
        );
        let row = next.outreach.pop().context("Missing request.")?;
        ensure!(
            self.outreach.iter().all(|e| e.item == row.item),
            "Different agreement."
        );
        if let Some(old) = self.outreach.iter_mut().find(|e| e.request == row.request) {
            ensure!(
                old.reply.awaiting_send() || old.reply.rejected(),
                "Already released."
            );
            *old = row;
        } else {
            ensure!(self.outreach.len() < 12, "Too many requests.");
            self.outreach.push(row);
        }
        self.polling = None;
        self.summarize();
        Ok(())
    }

    // Freeze the scope of a question. A later deadline must never silently
    // add another recipient to an owner decision.
    pub(super) fn deadline_due(&mut self, now: DateTime<Utc>) -> bool {
        if self.question.is_none() {
            let eligible = self.outreach.iter().any(|e| e.can_remind(now));
            self.targets = self
                .outreach
                .iter()
                .filter(|e| e.ask(now) && (!eligible || e.can_remind(now)))
                .map(|e| e.draft.clone())
                .collect();
        }
        !self.targets.is_empty()
    }

    pub(super) fn deadline_question(&self, q: &mut Question, now: DateTime<Utc>) {
        let rows: Vec<_> = self
            .outreach
            .iter()
            .filter(|e| self.targets.contains(&e.draft))
            .collect();
        if rows.is_empty() {
            return;
        }
        let who = names(&rows.iter().map(|e| e.name.as_str()).collect::<Vec<_>>());
        q.question = if rows.iter().any(|e| e.unread()) {
            format!("I cannot confirm a reply from {who}. What should happen next?")
        } else {
            format!("No answer from {who}. What should happen next?")
        };
        q.options = [KEEP, CONTINUE, STOP].map(String::from).into();
        if rows.iter().all(|e| e.can_remind(now)) {
            q.options.insert(1, REMIND.into());
        }
    }

    pub(super) fn decide(&mut self, q: &Question, choice: &str, now: DateTime<Utc>) -> Result<()> {
        for e in self
            .outreach
            .iter_mut()
            .filter(|e| self.targets.contains(&e.draft) && e.silent())
        {
            e.problems = 0;
            if choice == REMIND {
                // The answer is already on disk and is replayed every pass,
                // so an error here would stop the whole task's wait. The
                // owner is asked again, without the offer that failed.
                let staged = q
                    .task_id
                    .as_deref()
                    .context("No reminder task.")
                    .and_then(|task| e.remind(task, &self.session, &q.id));
                if let Err(err) = staged {
                    tracing::warn!("a reminder could not be drafted: {err:#}");
                    e.nudged = true;
                }
            } else if choice == KEEP {
                e.deadline = e
                    .reply
                    .deadline(now)
                    .context("Cannot extend reply deadline.")?;
            } else {
                e.without = true;
                // Nothing more is asked about somebody the owner went on without.
                e.reply.count = 0;
                self.go_ahead = true;
            }
        }
        self.targets.clear();
        self.summarize();
        Ok(())
    }

    /// Something the next pass must read that no clock on the wait shows.
    pub(super) fn outreach_pending(&self, now: DateTime<Utc>) -> bool {
        self.outreach.iter().any(|e| {
            e.question.is_some()
                || e.reply.count > 0
                || e.ask(now)
                || (!e.without && e.reply.awaiting_send())
                || (e.reminder.is_some() && !e.nudged)
        })
    }

    pub(super) fn has_other(&self) -> bool {
        self.outreach.iter().any(|e| e.question.is_some())
    }

    pub(super) fn other_answer(&mut self, q: &Question) -> Result<bool> {
        let Some(e) = self
            .outreach
            .iter_mut()
            .find(|e| e.question.as_ref() == Some(&q.id))
        else {
            return Ok(false);
        };
        if q.status == crate::questions::ANSWERED {
            if choice(q, q.answer.as_deref().context("Missing decision.")?)? == CONTINUE {
                self.go_ahead = true;
                self.wakes = 0;
                if self.state == State::Fired && self.claim.is_none() {
                    self.state = State::Waiting;
                }
            }
        } else if !q.closed_unanswered() {
            return Ok(true);
        }
        e.reply.count = 0;
        e.question = None;
        Ok(true)
    }

    pub(super) fn other_questions(
        &mut self,
        questions: &QuestionStore,
        ids: &mut Vec<String>,
        task: &str,
        now: DateTime<Utc>,
    ) -> Result<Vec<Question>> {
        let mut out = vec![];
        for i in 0..self.outreach.len() {
            if let Some(id) = self.outreach[i].question.clone() {
                if self.state == State::Cancelled {
                    withdraw_id(questions, &id)?;
                    self.outreach[i].question = None;
                    continue;
                }
                if questions.exists(&id)? {
                    let q = questions.get(&id)?;
                    ensure!(
                        q.kind == QuestionKind::Wait
                            && q.task_id.as_deref() == Some(task)
                            && q.id == id,
                        "Wrong thread question."
                    );
                    self.other_answer(&q)?;
                }
            }
            let e = &mut self.outreach[i];
            if e.reply.count == 0 || self.state == State::Cancelled {
                continue;
            }
            let id = e
                .question
                .get_or_insert_with(crate::session::Session::new_id)
                .clone();
            if !ids.contains(&id) {
                ids.push(id.clone());
            }
            let text=format!("{} other or automatic message(s) on the thread with {}. Should the task continue now?",e.reply.count,e.name);
            let mut q = self.question(&id, task, now);
            q.question = text;
            q.options = [KEEP, CONTINUE].map(String::from).into();
            out.push(q);
        }
        Ok(out)
    }
}

impl Wait {
    pub fn proceed_without(&mut self, id: &str) -> Result<()> {
        if let Some(row) = self.outreach.iter_mut().find(|e| e.request == id) {
            ensure!(!row.reply.watching(), "This request has a reply watch.");
            row.without = true;
        }
        if !self
            .outreach
            .iter()
            .any(|e| e.silent() || (!e.without && e.reply.awaiting_send()))
        {
            self.state = State::Cancelled;
        }
        self.summarize();
        Ok(())
    }
}

impl Wait {
    pub(crate) fn forget_questions(&mut self, questions: &QuestionStore) -> Result<()> {
        for id in self.outreach.iter().filter_map(|e| e.question.as_deref()) {
            withdraw_id(questions, id)?;
        }
        withdraw(questions, self)
    }
}
