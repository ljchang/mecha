// The invented box behind the documentation demo.
//
// Every name, mailbox, thread and note in this file is fiction. That is not a
// stylistic choice: this repository is public, the docs site embeds this build
// at <https://docs.mecha-factory.ai/demo/>, and the real surface is a view onto
// one person's mail, calendar and knowledge graph. There is no redaction pass
// that could make a real screenshot safe, so the demo never starts from one.
//
// The *shapes* here are not invented. Each one was read off the handler that
// serves it (`mecha-cli/src/commands/serve/`) and the component that renders it
// (`web/src/lib/`), so a field that appears here appears because something
// draws it. `npm run check-demo` in the docs site re-checks the route list
// against the router, which is the half a person forgets.
//
// The cast, once, so it stays consistent across pages:
//
//   Priya Raghavan   a postdoc in the owner's group
//   Tomas Lindqvist  an editor at the Journal of Applied Cognition
//   Amara Osei       a collaborator in Cape Town
//   Wen Li           a second-year graduate student
//   Hollis Barnett   the department's administrator
//   Fairhaven        the university; the Ostrander Prize is its award
//   Robin            the owner, who signs drafts (they/them)

export const OWNER = 'demo@example.com';

// --- the dashboard -------------------------------------------------------

export const summary = {
  owner: OWNER,
  // All nine rows `collect_queues()` pushes, in its order, with its `opens`
  // strings verbatim. The depths and details are invented; the names and the
  // commands are not, because the home page now *prints* `opens` on any queue
  // with no page behind it — a fixture that made one up would be teaching the
  // demo's reader a command that does not exist.
  queues: [
    {
      queue: 'graph candidates',
      depth: 12,
      detail: 'from last night’s extraction',
      opens: 'mecha review list',
    },
    {
      queue: 'graph entities',
      depth: 4,
      detail: '2 detector(s) with something to say',
      opens: 'mecha-graph proposals list',
    },
    {
      queue: 'graph shadow',
      depth: 2,
      detail: '31 unreviewed facts live, 2 ever served',
      opens: 'mecha review shadow',
    },
    {
      queue: 'outbox drafts',
      depth: 4,
      detail: '2 replies, 1 new message, 1 calendar hold',
      opens: 'mecha outbox',
    },
    {
      queue: 'blocked questions',
      depth: 1,
      detail: '1 asked with third-party content in the conversation',
      opens: 'mecha questions',
    },
    {
      queue: 'front-door requests',
      depth: 1,
      detail: 'a speaking invitation, extracted',
      opens: 'mecha frontdoor list',
    },
    {
      queue: 'rule proposals',
      depth: 1,
      detail: '1 retirement proposed',
      opens: 'mecha proposals',
    },
    {
      queue: 'image candidates',
      depth: 1,
      detail: '1 character(s), 0 style(s) proposed by a model',
      opens: 'mecha imagelib list --all',
    },
  ],
  // A finding rather than an empty list, because a dashboard that can only
  // ever say "fine" is a dashboard nobody believes.
  doctor: [
    {
      component: 'outbox',
      severity: 'broken',
      summary: 'release failed: delivery outcome unknown — inspect the destination before retrying',
    },
    {
      component: 'mail',
      severity: 'attention',
      summary: 'the personal account’s token expires in 6 days',
    },
  ],
  errors: [],
};

// --- the image library -----------------------------------------------------

// The shape `/api/library` serves (`serve/library.rs`'s `list`), with the
// invented cast and no portraits: a demo has no pictures to show, and a
// tile without one renders its kind. `shown` is what approval sends back.
export const library = {
  entries: [
    { kind: 'character', name: 'john', version: 1, status: 'approved', origin: 'owner', locked: false, text: 'a man in his early 50s with a square jaw and a short grey-streaked beard; tall and heavyset', created: '2026-09-28T21:00:00Z', portrait: null, shown: '0'.repeat(64) },
    { kind: 'character', name: 'maya', version: 1, status: 'approved', origin: 'owner', locked: false, text: 'a woman in her mid-30s with short tightly curled black hair; slim and of average height', created: '2026-09-28T21:00:00Z', portrait: null, shown: '1'.repeat(64) },
    { kind: 'character', name: 'sam', version: 1, status: 'candidate', origin: 'model_clean', locked: false, text: 'a 16-year-old boy with a mop of sandy hair, freckles and braces, lanky and tall for his age', created: '2026-09-28T22:03:00Z', portrait: null, shown: '2'.repeat(64) },
    { kind: 'style', name: 'watercolour', version: 1, status: 'approved', origin: 'owner', locked: false, text: 'loose watercolour illustration, soft washes bleeding at the edges, visible paper texture', created: '2026-09-28T21:00:00Z', portrait: null, shown: '3'.repeat(64) },
  ],
  unlocked: false,
  has_password: false,
  unreadable: 0,
};

// --- mail ----------------------------------------------------------------

export const mail = [
  {
    thread_id: 'thr-paper', handle: 'paper', account: 'work', from: 'tavi@example.test', from_name: 'Tavi Moss',
    subject: 'Hyper study · preprint and data', summary: 'Asks for the preprint and a data link.',
    date: '2026-12-23T10:05:00Z', needs_me: true, urgency: 'now', state: 'classified',
    bucket: 'respond', proposed: 'reply', tags: ['research'], reply_line: 'Check what can be shared',
  },
  // The shape `/api/mail` serves (`serve/mail.rs`'s `Row`): the store's
  // state and the classifier's bucket and proposal, which is what the desktop
  // desk sorts into lanes and what Enter accepts.
  {
    thread_id: 'thr-8812',
    handle: '8812',
    account: 'work',
    from: 'editor@jac.example.org',
    from_name: 'Tomas Lindqvist',
    subject: 'Review request — manuscript JAC-2291',
    summary:
      'Asks whether you can review a 9,000-word manuscript on retrieval practice. Wants an answer by Friday; the review itself would be due in three weeks.',
    date: '2026-08-28T14:02:00Z',
    needs_me: true,
    urgency: 'today',
    state: 'classified',
    bucket: 'respond',
    proposed: 'reply',
    tags: ['review', 'deadline'],
    deadline: '2026-09-04',
  },
  {
    thread_id: 'thr-8809',
    handle: '8809',
    account: 'work',
    from: 'hbarnett@fairhaven.example.edu',
    from_name: 'Hollis Barnett',
    subject: 'Ostrander Prize nominations close Monday',
    summary:
      'The department needs one nomination letter per faculty member. You told Hollis in March you would nominate someone from the group.',
    date: '2026-08-28T11:20:00Z',
    needs_me: true,
    urgency: 'today',
    state: 'classified',
    bucket: 'respond',
    proposed: 'task',
    tags: ['admin', 'promised'],
    deadline: '2026-09-01',
  },
  {
    thread_id: 'thr-8804',
    handle: '8804',
    account: 'personal',
    from: 'amara@osei.example.net',
    from_name: 'Amara Osei',
    subject: 'Re: the Cape Town visit in November',
    summary:
      'Confirms the 12th–16th works on her side and asks whether you want the seminar slot on the Thursday or the Friday.',
    date: '2026-08-27T09:15:00Z',
    needs_me: true,
    urgency: 'week',
    state: 'classified',
    bucket: 'respond',
    proposed: 'reply',
    tags: ['travel'],
    deadline: null,
  },
  {
    thread_id: 'thr-8799',
    handle: '8799',
    account: 'work',
    from: 'wli@fairhaven.example.edu',
    from_name: 'Wen Li',
    subject: 'draft of chapter 2 — no rush',
    summary:
      'Sends a chapter draft and says explicitly there is no deadline. Parked until the review decision is out of the way.',
    date: '2026-08-25T16:40:00Z',
    needs_me: false,
    urgency: '',
    state: 'parked',
    bucket: 'respond',
    proposed: 'reply',
    tags: ['students'],
    deadline: null,
  },
  {
    thread_id: 'thr-8791',
    handle: '8791',
    account: 'work',
    from: 'it-notices@fairhaven.example.edu',
    from_name: 'Fairhaven IT',
    subject: 'Scheduled maintenance, Sunday 02:00–06:00',
    summary: 'Notification only. Nothing is asked of you.',
    date: '2026-08-27T08:00:00Z',
    needs_me: false,
    urgency: '',
    state: 'classified',
    bucket: 'notify',
    proposed: 'archive',
    tags: ['noise'],
    deadline: null,
  },
  {
    thread_id: 'thr-8790',
    handle: '8790',
    account: 'work',
    from: 'it-notices@fairhaven.example.edu',
    from_name: 'Fairhaven IT',
    subject: 'Password expiry reminder',
    summary: 'Automated reminder; your password was already changed last week.',
    date: '2026-08-26T08:00:00Z',
    needs_me: false,
    urgency: '',
    state: 'classified',
    bucket: 'notify',
    proposed: 'archive',
    tags: ['noise'],
    deadline: null,
  },
  {
    thread_id: 'thr-8786',
    handle: '8786',
    account: 'personal',
    from: 'holds@fairhaven-library.example.org',
    from_name: 'Fairhaven Library',
    subject: 'Your hold is ready for collection',
    summary: 'A book you reserved is at the front desk until Friday.',
    date: '2026-08-26T13:41:00Z',
    needs_me: false,
    urgency: 'week',
    state: 'classified',
    bucket: 'notify',
    proposed: 'task',
    tags: ['personal'],
    deadline: null,
  },
];

export const mailInbox = [
  // `mecha mail recent --json`'s rows, which `/api/mail/inbox` passes through:
  // the plain inbox, untriaged, so no verdict fields. One row per *message*,
  // so a thread with a follow-up appears twice (thr-8812 below).
  {
    thread_id: 'thr-8812',
    account: 'work',
    from: 'Tomas Lindqvist <editor@jac.example.org>',
    subject: 'Re: Review request — manuscript JAC-2291',
    snippet: 'A gentle nudge on the review request below.',
    date: '2026-08-28T16:30:00Z',
    unread: true,
  },
  {
    thread_id: 'thr-8812',
    account: 'work',
    from: 'Tomas Lindqvist <editor@jac.example.org>',
    subject: 'Review request — manuscript JAC-2291',
    snippet: 'Would you be willing to review the attached manuscript…',
    date: '2026-08-28T14:02:00Z',
    unread: true,
  },
  {
    thread_id: 'thr-8811',
    account: 'personal',
    from: 'Fairhaven Library <holds@fairhaven-library.example.org>',
    subject: 'Your hold is ready for collection',
    snippet: 'A book you reserved is at the front desk until Friday.',
    date: '2026-08-28T13:41:00Z',
    unread: false,
  },
  {
    thread_id: 'thr-8809',
    account: 'work',
    from: 'Hollis Barnett <hbarnett@fairhaven.example.edu>',
    subject: 'Ostrander Prize nominations close Monday',
    snippet: 'One nomination letter per faculty member, by Monday.',
    date: '2026-08-28T11:20:00Z',
    unread: true,
  },
];

// Every account's calendars, as `mecha mail calendars --json` gives them.
// What `/api/mail/contacts` relays from `mecha-graph contacts --json`: the
// demo's own cast, the people its mail fixtures already name, by rank.
export const mailContacts = [
  { node_id: 'person-demo-1', node_type: 'person', name: 'Tomas Lindqvist', email: 'editor@jac.example.org', interaction_count: 14, last_email_at: '2026-11-28', last_seen_at: '2026-11-28' },
  { node_id: 'person-demo-2', node_type: 'person', name: 'Hollis Barnett', email: 'hbarnett@fairhaven.example.edu', interaction_count: 9, last_email_at: '2026-11-25', last_seen_at: '2026-11-25' },
  { node_id: 'person-demo-3', node_type: 'person', name: 'Amara Osei', email: 'amara.osei@lab.example.edu', interaction_count: 31, last_email_at: '2026-11-30', last_seen_at: '2026-11-30' },
  { node_id: 'person-demo-4', node_type: 'person', name: 'Wen Li', email: 'wen.li@lab.example.edu', interaction_count: 22, last_email_at: '2026-11-29', last_seen_at: '2026-11-29' },
];

export const mailCalendars = [
  { account: 'work', calendars: [
    { id: 'owner@work.example.edu', name: 'Calendar', is_primary: true, can_edit: true },
    { id: 'lab-shared', name: 'Lab — shared', is_primary: false, can_edit: true },
    { id: 'holidays', name: 'US Holidays', is_primary: false, can_edit: false },
  ] },
  { account: 'personal', calendars: [
    { id: 'owner@personal.example.org', name: 'Personal', is_primary: true, access_role: 'owner' },
    { id: 'family', name: 'Family', is_primary: false, access_role: 'writer' },
  ] },
];

/** The scheduled jobs' fires this week, for the calendar's jobs layer. */
export function calendarJobs(now = Date.now()) {
  const today = new Date(now);
  const monday = Date.UTC(today.getUTCFullYear(), today.getUTCMonth(), today.getUTCDate() - ((today.getUTCDay() + 6) % 7));
  const at = (i, h, m) => new Date(monday + i * 86400000 + (h * 60 + m) * 60000).toISOString().replace('.000Z', 'Z');
  return {
    problems: 0,
    jobs: [
      { name: 'morning-brief', description: 'Morning brief', dense: false, fires: [0, 1, 2, 3, 4].map((i) => at(i, 12, 30)) },
      { name: 'inbox-sweep', description: null, dense: true, fires: [] },
    ],
  };
}

// `/api/calendar/events`: the month as `mecha-mail events` gives it, with the
// zone and read time `serve` adds. The week is the reader's own — the Monday
// of whichever week `now` falls in — so the page opens on events rather than
// on a week that passed when this was written. Stamps are UTC instants; in
// New York the working ones land between 9am and 5pm.
export function calendarMonth(month, now = Date.now()) {
  const today = new Date(now);
  const monday = new Date(Date.UTC(today.getUTCFullYear(), today.getUTCMonth(), today.getUTCDate() - ((today.getUTCDay() + 6) % 7)));
  const day = (i) => new Date(monday.getTime() + i * 86400000).toISOString().slice(0, 10);
  const at = (i, hhmm) => `${day(i)}T${hhmm}:00Z`;
  const ev = (event_id, title, start_time, end_time, more = {}) => ({
    event_id, title, start_time, end_time, is_all_day: false, status: 'confirmed',
    description: null, location: null, attendees: [], organizer: null, html_link: null, ...more,
  });
  const allDay = (event_id, title, from, to, more = {}) => ev(event_id, title, day(from), day(to), { is_all_day: true, ...more });
  const events = {
    'owner@work.example.edu': [
      ev('w1', 'Lab meeting', at(0, '15:00'), at(0, '16:00'), { location: 'Room 214', attendees: ['amara.osei@lab.example.edu', 'wen.li@lab.example.edu'], organizer: 'owner@work.example.edu', series_id: 'w1-series' }),
      ev('w2', 'Wen: thesis outline', at(1, '14:30'), at(1, '15:15'), { attendees: ['wen.li@lab.example.edu'] }),
      ev('w3', 'Faculty meeting', at(2, '17:00'), at(2, '18:30'), { location: 'Barnett Hall', organizer: 'hbarnett@fairhaven.example.edu', description: 'Agenda: hiring plan, then the spring teaching schedule.' }),
      ev('w4', 'Reviewer call', at(2, '18:00'), at(2, '18:45'), { attendees: ['editor@jac.example.org'], organizer: 'editor@jac.example.org' }),
      ev('w5', 'Writing block', at(3, '14:00'), at(3, '17:00')),
      ev('w6', 'Seminar: visiting speaker', at(4, '20:00'), at(4, '21:15'), { location: 'Auditorium B' }),
      // Tuesday's scanner booking covers three sessions. The last is
      // also on the lab calendar, and the first two overlap.
      ev('w7', 'Pilot scan', at(1, '18:30'), at(1, '19:15')),
      ev('w8', 'Consent review', at(1, '19:00'), at(1, '19:45')),
      ev('w9', 'Scan debrief', at(1, '20:00'), at(1, '20:45'), { location: 'Maple Annex' }),
      ev('w10', 'Grant call', at(1, '14:00'), at(1, '16:00')),
      ev('w11', 'Office hours', at(1, '15:30'), at(1, '16:30')),
    ],
    'lab-shared': [
      ev('l1', 'Scanner booked', at(1, '18:00'), at(1, '21:00')),
      ev('l2', 'Scanner booked', at(3, '18:00'), at(3, '20:00')),
      allDay('l3', 'Amara away', 3, 5),
      ev('l4', 'Scan debrief', at(1, '20:00'), at(1, '20:45'), { location: 'Maple Annex' }),
      ev('l5', 'Lab tour', at(1, '14:45'), at(1, '15:15')),
    ],
    holidays: [],
    'owner@personal.example.org': [
      ev('p1', 'Dentist', at(1, '13:00'), at(1, '13:45')),
      ev('p2', 'Dinner', at(4, '23:30'), `${day(5)}T01:30:00Z`, { location: 'The corner place' }),
    ],
    family: [allDay('f1', 'School concert', 2, 3), ev('f2', 'Hike', at(5, '15:00'), at(5, '19:00'))],
  };
  return {
    month,
    zone: 'America/New_York',
    time_min: `${month}-01T05:00:00Z`,
    time_max: `${month}-28T05:00:00Z`,
    read_at: new Date(now - 40000).toISOString(),
    choices: [],
    accounts: mailCalendars.map((a) => ({
      account: a.account,
      calendars: a.calendars.map((c) => ({
        id: c.id,
        name: c.name,
        is_primary: c.is_primary,
        can_edit: c.can_edit ?? ['owner', 'writer'].includes(c.access_role),
        quiet_edits: a === mailCalendars[0],
        whole_notes: a === mailCalendars[0],
        events: events[c.id] ?? [],
      })),
    })),
  };
}

export const mailRead = {
  'thr-paper': {
    subject: 'Hyper study · preprint and data', meta: 'Tavi Moss <tavi@example.test> · work · 2026-12-23',
    body: 'Hi! Could you send Sora’s preprint and data?\nI mean the Hyper study.\nThanks, Tavi',
  },
  // The demo reply's thread as it is *now*: the two messages the draft was
  // written from, and one that arrived while it waited in the outbox — so
  // the outbox's reread has something to find.
  'thr-8812': {
    raw: [
      '--- [work] From: Tomas Lindqvist <editor@example.edu> · 2026-08-27T13:20:00Z\nCalendar date: Thursday 2026-08-27 -04:00\nSubject: Review request — manuscript JAC-2291\nMessage id (for mail_reply): AAMkADFiNjVi…\n\nDear colleague,\n\nWould you be willing to review the attached manuscript?',
      '--- [work] From: Tomas Lindqvist <editor@example.edu> · 2026-08-28T15:02:11Z\nCalendar date: Friday 2026-08-28 -04:00\nSubject: Re: Review request — manuscript JAC-2291\nMessage id (for mail_reply): AAMkADFiNjVj…\n\nA gentle nudge — I would need to know by **Friday** whether you can take it on.',
      '--- [work] From: Ines Okafor <ines@example.edu> · 2026-08-29T09:12:40Z\nCalendar date: Saturday 2026-08-29 -04:00\nSubject: Re: Review request — manuscript JAC-2291\nMessage id (for mail_reply): AAMkADFiNjVk…\n\nTomas — I can take this one if it still needs a reviewer; I know the retrieval-practice literature well.',
      '--- end of thread · 3 messages',
    ].join('\n\n'),
  },
  fallback: {
    subject: 'Review request — manuscript JAC-2291',
    meta: 'Tomas Lindqvist <editor@jac.example.org> · work · 2026-08-28 14:02',
    body: `Dear Professor,

Would you be willing to review the attached manuscript, "Spacing effects in
applied retrieval practice", for the Journal of Applied Cognition? It runs to
about 9,000 words.

I would need to know by Friday whether you can take it on. If you can, the
review itself would be due **three weeks** after that.

- Manuscript: [JAC-2291 on the submission site](https://nam12.safelinks.protection.outlook.com/?url=https%3A%2F%2Fsubmit.jac.example.org%2Fms%2FJAC-2291&data=05%7C02&reserved=0)
- Reviewer guidelines: https://jac.example.org/reviewers

With thanks,
Tomas Lindqvist
Associate Editor`,
  },
};

// --- the outbox ----------------------------------------------------------

const draftReply = {
  id: 'ob-4417',
  thread_id: 'thr-8812',
  message_id: null,
  account: null,
  tool: 'mail__mail_reply',
  kind: 'message',
  label: 'Reply',
  headline: '',
  snippet:
    'Thank you for thinking of me. I can take this one on — three weeks from Friday puts the review just before I travel, which works. Please send…',
  status: 'pending',
  created_at: '2026-08-29T07:41:12Z',
  tainted: true,
  edited: false,
};

const draftNomination = {
  id: 'ob-4418',
  tool: 'mail__mail_send',
  kind: 'message',
  label: 'New mail',
  headline: 'Ostrander Prize nomination — Priya Raghavan',
  snippet:
    'I am nominating Priya Raghavan for the Ostrander Prize. Priya joined the group in 2024 and has since led the replication effort that…',
  status: 'pending',
  created_at: '2026-08-29T07:41:48Z',
  tainted: false,
  edited: true,
};

const draftHold = {
  id: 'ob-4419',
  tool: 'mail__calendar_create_event',
  kind: 'message',
  label: 'Calendar event',
  headline: 'Seminar — Cape Town (hold)',
  snippet: 'location: Department of Psychology, seminar room 2',
  status: 'pending',
  created_at: '2026-08-29T07:42:03Z',
  tainted: true,
  edited: false,
  account: 'personal',
  start_time: '2026-11-12T15:00:00+02:00',
  end_time: '2026-11-12T16:30:00+02:00',
  timezone: 'Africa/Johannesburg',
  all_day: false,
};

// A reply whose send could not be confirmed: the state a draft is left in
// when the tool answered with an error, until the owner checks Sent.
const draftStuck = {
  id: 'ob-4416',
  tool: 'mail__mail_reply',
  kind: 'message',
  label: 'Reply',
  headline: '',
  snippet: 'Happy to — Thursday at two works. I will bring the revised figures.',
  status: 'pending',
  created_at: '2026-08-29T06:10:02Z',
  tainted: true,
  edited: false,
};

export const outbox = {
  pending: [draftHold, draftNomination, draftReply, draftStuck],
  // A count, not a list: the pane renders `{pending.length} pending ·
  // {resolved} resolved` and never draws the resolved rows.
  resolved: 2,
};

// The delivery task links back to the first of these sent records.
export const outboxResolved = [
    {
      id: 'ob-4402',
      tool: 'mail__mail_send',
      kind: 'message',
      label: 'New mail',
      headline: 'Delivery slot',
      snippet: 'Could you confirm the delivery slot for the lamps?',
      status: 'sent',
      created_at: new Date(Date.now() - 7200000).toISOString(),
      resolved_at: new Date(Date.now() - 3600000).toISOString(),
      tainted: false,
      edited: false,
    },
    {
      id: 'ob-4398',
      tool: 'mail__mail_send',
      kind: 'message',
      label: 'New mail',
      headline: 'Re: conference travel budget',
      snippet: 'Rejected — the figure was wrong and I would rather write this one myself.',
      status: 'rejected',
    created_at: '2026-08-28T09:03:11Z',
    tainted: false,
    edited: false,
  },
];

export const reviewSchedule = 'Review schedule\nAccept by Friday. Return comments three weeks later.\n';
const reviewFile = {
  name: 'schedule.txt', path: 'reviews/schedule.txt', size: 69,
  sha256: '1c9509084c4873389ab3e1a85d8962b0ea85552fdba2f3269487892f68e0af9c',
};
const replyBody = `Dear Tomas,

Thank you for thinking of me. I can take this one on — three weeks from Friday puts the review just before I travel, which works. My [availability](https://example.com/availability) is up to date.

I attached the review schedule. Please send the manuscript when you are ready.

Best wishes`;

export const outboxDetail = {
  'ob-4402': {
    ...outboxResolved[0],
    body: outboxResolved[0].snippet,
    args: { to: 'dispatch@example.org', subject: 'Delivery slot', body_markdown: outboxResolved[0].snippet },
  },
  'ob-4416': {
    id: 'ob-4416',
    tool: 'mail__mail_reply',
    label: 'Reply',
    headline: '',
    kind: 'message',
    status: 'pending',
    created_at: '2026-08-29T06:10:02Z',
    summary: 'mail_reply',
    taint: { private: true, untrusted: true, armed: true },
    headers: [],
    body: 'Happy to — Thursday at two works. I will bring the revised figures.\n\nBest',
    other: [['reply_all', 'false'], ['thread_id', 'AAQkADk2ZTFh']],
    edited: false,
    error: 'Delivery outcome unknown; inspect the destination before retrying. the provider did not answer in time',
    delivery_uncertain: true,
    args: { thread_id: 'AAQkADk2ZTFh', reply_all: false, body_markdown: 'Happy to — Thursday at two works.' },
    session_id: '20260829T060900-b12e',
    sources: [
      {
        tool: 'mail__mail_get_thread',
        keys: ['thread_id'],
        heading: 'drafted from — third-party content via mail__mail_get_thread (thread_id), not part of your draft:',
        join: 'asked',
        text: '--- [work] From: Ines Okafor <ines@fairhaven.example.edu> · 2026-08-28T20:44:00Z\nCalendar date: Friday 2026-08-28 -04:00\nSubject: Figures for the renewal\nMessage id (for mail_reply): AAMkADk2…\n\nCould we go through the figures on Thursday afternoon?\n\n--- end of thread · 1 message',
      },
    ],
  },
  'ob-4417': {
    id: 'ob-4417',
    tool: 'mail__mail_reply',
    label: 'Reply',
    headline: '',
    kind: 'message',
    status: 'pending',
    created_at: '2026-08-29T07:41:12Z',
    summary: 'mail_reply to thr-8812',
    // Both flags set: the run read the owner's calendar and a stranger's mail
    // in one conversation. The card says so, and the send stayed staged.
    taint: { private: true, untrusted: true, armed: true },
    // What a staged reply really carries: a thread id, prose and a file. The
    // account is looked up from the thread when it sends.
    headers: [],
    body: replyBody,
    other: [['attachments', JSON.stringify([reviewFile])], ['reply_all', 'false'], ['thread_id', draftReply.thread_id]],
    edited: false,
    error: null,
    delivery_uncertain: false,
    args: {
      thread_id: draftReply.thread_id,
      reply_all: false,
      body_markdown: replyBody,
      attachments: [reviewFile],
    },
    session_id: '20260829T074002-a91c',
    sources: [
      {
        tool: 'mail__mail_get_thread',
        keys: ['thread_id'],
        heading: 'drafted from — third-party content via mail__mail_get_thread (thread_id), not part of your draft:',
        join: 'asked',
        text: '--- [work] From: Tomas Lindqvist <editor@example.edu> · 2026-08-27T13:20:00Z\nCalendar date: Thursday 2026-08-27 -04:00\nSubject: Review request — manuscript JAC-2291\nMessage id (for mail_reply): AAMkADFiNjVi…\n\nDear colleague,\n\nWould you be willing to review the attached manuscript for the *Journal of Affective Computation*? The abstract is below.\n\nWith thanks,\nTomas\n\n--- [work] From: Tomas Lindqvist <editor@example.edu> · 2026-08-28T15:02:11Z\nCalendar date: Friday 2026-08-28 -04:00\nSubject: Re: Review request — manuscript JAC-2291\nMessage id (for mail_reply): AAMkADFiNjVj…\n\nA gentle nudge — I would need to know by **Friday** whether you can take it on, so I can line up a second reviewer.\n\nTomas\n\n--- end of thread · 2 messages',
      },
      {
        tool: 'mail__calendar_list',
        keys: ['from', 'to'],
        heading: 'asked mail__calendar_list(from: 2026-09-19, to: 2026-09-26)',
        join: 'asked',
        text: 'Sep 22–26 — Cape Town (tentative). Nothing else held that week.',
      },
    ],
  },
  'ob-4418': {
    id: 'ob-4418',
    tool: 'mail__mail_send',
    label: 'New mail',
    headline: 'Ostrander Prize nomination — Priya Raghavan',
    kind: 'message',
    status: 'pending',
    created_at: '2026-08-29T07:41:48Z',
    summary: 'mail_send to awards@fairhaven.example.edu',
    taint: { private: true, untrusted: false, armed: false },
    headers: [
      ['to', 'awards@fairhaven.example.edu'],
      ['subject', 'Ostrander Prize nomination — Priya Raghavan'],
      ['account', 'work'],
    ],
    body: `I am nominating Priya Raghavan for the Ostrander Prize.

Priya joined the group in 2024 and has since led the replication effort that became the lab's most-cited output of the year. She did the unglamorous half of that work — the pre-registration, the analysis plan, the two failed pilots — and then wrote it up honestly.`,
    other: [],
    edited: true,
    error: null,
    args: { to: 'awards@fairhaven.example.edu', account: 'work' },
    session_id: '20260829T074002-a91c',
    sources: [],
  },
  'ob-4419': {
    id: 'ob-4419',
    tool: 'mail__calendar_create_event',
    label: 'Calendar event',
    headline: 'Seminar — Cape Town (hold)',
    kind: 'message',
    status: 'pending',
    created_at: '2026-08-29T07:42:03Z',
    summary: 'calendar_create_event',
    taint: { private: true, untrusted: true, armed: true },
    headers: [['title', 'Seminar — Cape Town (hold)']],
    body: null,
    other: [
      ['start_time', '2026-11-12T15:00:00+02:00'],
      ['end_time', '2026-11-12T16:30:00+02:00'],
      ['account', 'personal'],
      ['location', 'Department of Psychology, seminar room 2'],
      ['attendees', 'host@uct.example.org'],
    ],
    edited: false,
    // A staged call that has already failed once, with the reason on the card
    // rather than two fields away in the store.
    error: null,
    // The attendee is the thing to catch: an invitation goes to the host.
    args: {
      title: 'Seminar — Cape Town (hold)',
      start_time: '2026-11-12T15:00:00+02:00',
      end_time: '2026-11-12T16:30:00+02:00',
      timezone: 'Africa/Johannesburg',
      account: 'personal',
      location: 'Department of Psychology, seminar room 2',
      attendees: ['host@uct.example.org'],
      description: '**Talk:** spacing effects in applied retrieval practice. Slides due to the host a week before — see [the programme](https://uct.example.org/seminars/2026).',
    },
    session_id: '20260829T074002-a91c',
    sources: [],
  },
};

// --- the front door ------------------------------------------------------

export const frontdoor = {
  requests: [
  {
    seq: 41,
    type_id: 'speaking',
    topic: 'Keynote — Nordic Cognition Meeting, June 2027',
    state: 'open',
    created_at: '2026-08-29T05:14:00Z',
    urgency_claimed: 'high',
    valid: true,
      extraction_error: null,
      reading: null,
    },
  ],
};

// --- the factory ----------------------------------------------------------

export const factory = {
  dir: '/home/demo/.mecha/factory/types',
  instruments: [
    { id: 'book', kind: 'booking', title: 'Book a meeting', path: '/home/demo/.mecha/factory/types/book.toml', problem: null },
    { id: 'speaking', kind: 'request', title: 'Invite me to speak', path: '/home/demo/.mecha/factory/types/speaking.toml', problem: null },
  ],
};

const demoHours = {
  timezone: 'America/New_York',
  durations: [30, 60],
  buffer_minutes: 10,
  min_notice_hours: 24,
  horizon_days: 60,
  per_day_cap: 3,
  windows: [
    { day: 'tue', start: '13:00', end: '17:00' },
    { day: 'thu', start: '09:30', end: '12:00' },
  ],
  overrides: [],
};

// Slots generated from today, so the preview always has a fortnight to show
// — fixed dates would leave the demo's preview empty after the first week.
// Tuesday afternoons and Thursday mornings, New York, half-hour starts.
function demoSlots(now) {
  const out = [];
  const day = new Date(now);
  day.setUTCHours(0, 0, 0, 0);
  for (let i = 2; i < 60; i++) {
    const d = new Date(day.getTime() + i * 86400000);
    const dow = d.getUTCDay();
    // 18:00Z is 13:00 or 14:00 in New York depending on DST; the demo shows
    // a plausible week, not a DST-correct one.
    const starts = dow === 2 ? [18, 18.5, 19, 20.5] : dow === 4 ? [14.5, 15] : [];
    for (const h of starts) {
      const start = new Date(d.getTime() + h * 3600000);
      for (const m of h === 20.5 ? [30] : [30, 60]) {
        out.push({ start: start.toISOString(), end: new Date(start.getTime() + m * 60000).toISOString(), duration_minutes: m });
      }
    }
  }
  return out;
}

export function factoryInstrument(id = 'book', now = Date.now()) {
  if (id === 'speaking') {
    // A form: no hours, only the requests it has brought in.
    return {
      id: 'speaking',
      kind: 'request',
      title: 'Invite me to speak',
      path: '/home/demo/.mecha/factory/types/speaking.toml',
      digest: 'demo',
      pipeline_days: 60,
      days: ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'],
      requests_open: 1,
      bookings: [],
    };
  }
  const slots = demoSlots(now);
  const nextTue = slots.find((s) => new Date(s.start).getUTCDay() === 2);
  return {
    id: 'book',
    kind: 'booking',
    title: 'Book a meeting',
    path: '/home/demo/.mecha/factory/types/book.toml',
    digest: 'demo',
    pipeline_days: 60,
    timer_pushes: true,
    days: ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'],
    requests_open: 1,
    hours: demoHours,
    preview: {
      instrument: 'book',
      timezone: 'America/New_York',
      horizon_days: 60,
      busy_generated_at: new Date(now - 6 * 60000).toISOString(),
      last_pushed_at: new Date(now - 6 * 60000).toISOString(),
      held_slots: 0,
      slots: slots.slice(1),
    },
    bookings: nextTue
      ? [{ seq: 44, start: nextTue.start, end: nextTue.end, duration_minutes: 30, reply_to: 'ines@fairhaven.example.edu', on_calendar: true, state: 'booked' }]
      : [],
  };
}

export const factoryForm = {
  id: 'speaking',
  kind: 'request',
  draft: false,
  published: true,
  digest: 'demo',
  kinds: ['text', 'long_text', 'email', 'url', 'date', 'integer', 'select', 'multi_select', 'bool'],
  text: 'id = "speaking"\nversion = 1\ntitle = "Invite me to speak"\n',
  form: {
    title: 'Invite me to speak',
    description: 'Tell me about the event; I read every invitation.',
    confirmation_heading: 'Thank you',
    confirmation_body: 'I will reply within two weeks.',
    fields: [
      { name: 'requester_email', label: 'Your email', help: null, kind: 'email', required: true, options: null, max_length: null },
      { name: 'event', label: 'The event', help: 'Name, place and dates', kind: 'text', required: true, options: null, max_length: 200 },
      { name: 'format', label: 'Format', help: null, kind: 'select', required: true, options: [{ value: 'keynote', label: 'Keynote' }, { value: 'panel', label: 'Panel' }], max_length: null },
    ],
  },
};

export const factoryFormPreview =
  '<html><head><style>body{font-family:sans-serif;padding:24px}label{display:block;margin:12px 0 4px}</style></head><body><h1>Invite me to speak</h1><p>Tell me about the event; I read every invitation.</p><form><label>Your email</label><input><label>The event</label><input><label>Format</label><select><option>Keynote</option><option>Panel</option></select></form></body></html>';

// --- the graph review queue ---------------------------------------------

export const queue = [
  {
    proposer: 'nightly-extractor',
    pending: 9,
    accepted_hist: 212,
    rejected_hist: 46,
    tier: 'solid',
  },
  {
    proposer: 'mail-distiller',
    pending: 3,
    accepted_hist: 18,
    rejected_hist: 11,
    tier: 'some',
  },
];

// --- notes ---------------------------------------------------------------

export const notes = {
  notes: [
    {
      uid: 'note-1181',
      body: 'Told Hollis in March I would nominate someone for the Ostrander Prize. Should be Priya — the replication work was hers end to end.',
      occurred_at: '2026-08-29T07:12:00Z',
    },
    {
      uid: 'note-1180',
      body: 'Amara wants a decision on Thursday vs Friday for the Cape Town seminar. Thursday is better: Friday I would be flying the same evening.',
      occurred_at: '2026-08-28T19:40:00Z',
    },
    {
      uid: 'note-1178',
      body: 'Wen asked whether the second study needs its own pre-registration. It does. Write this down somewhere the group can find it.',
      occurred_at: '2026-08-27T11:05:00Z',
    },
  ],
};

export const find = {
  results: [
    {
      kind: 'person',
      name: 'Priya Raghavan',
      statement: 'Postdoc in the group since 2024; led the retrieval-practice replication.',
      subject: 'Priya Raghavan',
      text: null,
    },
    {
      kind: 'commitment',
      name: null,
      statement: 'Promised Hollis Barnett a prize nomination — March 2026.',
      subject: 'Ostrander Prize',
      text: null,
    },
  ],
};

// --- the task board ------------------------------------------------------

export const taskOffers = {
  'assemble-and-draft': 'mecha can gather the material and write a draft, after you approve its plan.',
  'look-up': 'mecha can look this up and say where it found the answer.',
  'reach-someone': 'mecha can find the contact details or draft the message for you to send.',
  'decide': 'mecha can lay out the options and what each one means for you. You choose.',
  'wait-for': 'mecha can watch for this and tell you when it happens.',
};

export const projects = [
  { node_id: 'p-lamp', name: 'Lamp order', rank: 1 },
  { node_id: 'p-tiles', name: 'Mosaic supplies', layout: 'checklist' },
  { node_id: 'p-room', name: 'Room booking' },
  { node_id: 'p-fins', name: 'Paper gliders', last_activity_at: new Date(Date.now() - 45 * 86400000).toISOString() },
].map((p, i) => ({ status: 'active', node_type: 'project', layout: 'list', rank: null,
  position: i + 1, last_activity_at: new Date().toISOString(), ...p }));

export function projectFields(id) {
  const p = projects.find(p => p.node_id === id);
  return { project: p?.name ?? null, project_id: id || null, project_listed: !!p,
    project_position: p?.position ?? null, project_layout: p?.layout ?? null };
}

export const tasks = {
  items: [
    {
      id: 'tsk-3301', shape: 'look-up', lane: 'yours',
      created_at: '2026-11-20 09:00:00',
      name: 'Confirm the review deadline',
      notes: 'Check the calendar before agreeing.', now: true,
      status: 'next',
      project: 'service',
      context: '@desk',
      due_at: '2026-09-04',
      overdue: false,
      waiting_on: null,
      captured_from: { kind: 'mail', id: 'thr-8812' },
      session: null,
      run: null,
    },
    {
      id: 'tsk-3302',
      created_at: '2026-11-17 09:00:00',
      name: 'Prepare the award nomination',
      notes: null, now: false,
      status: 'waiting',
      project: 'service',
      context: '@writing',
      due_at: '2026-09-01',
      overdue: false,
      waiting_on: 'owner',
      captured_from: null,
      session: '20260829T074002-a91c',
      run: {
        recorded: true,
        cut_short: false,
        turns: 6,
        tool_calls: 9,
        tool_errors: 0,
        tool_denied: 0,
        tool_staged: 1,
        stop_cause: 'parked', conclusion: 'needs-you',
        ended_on_failed_call: false,
      },
    },
    {
      id: 'tsk-3303', shape: 'decide', lane: 'yours',
      created_at: '2026-11-14 09:00:00',
      name: 'Pick a seminar date',
      notes: null, now: false,
      status: 'next',
      project: 'travel',
      context: '@anywhere',
      due_at: null,
      overdue: false,
      waiting_on: null,
      captured_from: { kind: 'mail', id: 'thr-8804' },
      session: null,
      run: null,
    },
    {
      id: 'tsk-3408', ...projectFields('p-lamp'), project_by_mecha: true, name: 'Which form does the lamp order need?', status: 'next',
      shape: 'look-up', lane: 'mecha', offer: taskOffers['look-up'],
      notes: null, now: false, session: null, waiting_on: null,
    },
    {
      id: 'tsk-3404', ...projectFields('p-lamp'), name: 'Draft the crate inventory note for the lamp order', status: 'next',
      shape: 'assemble-and-draft', lane: 'shared', offer: taskOffers['assemble-and-draft'],
      notes: null, now: false, session: null, waiting_on: null,
    },
    {
      id: 'tsk-3403', ...projectFields('p-lamp'), name: 'Ask about the lamp order', status: 'next',
      shape: 'reach-someone', lane: 'shared', offer: taskOffers['reach-someone'],
      notes: null, now: false, session: null, waiting_on: null,
    },
    {
      id: 'tsk-3409', ...projectFields('p-room'), name: 'Pick a room for the workshop', status: 'next',
      shape: 'decide', lane: 'shared', offer: taskOffers.decide,
    },
    {
      id: 'tsk-3410', ...projectFields('p-room'), name: 'Wait for the room booking email', status: 'next',
      shape: 'wait-for', lane: 'shared', offer: taskOffers['wait-for'],
    },
    {
      id: 'tsk-3298',
      created_at: '2026-11-11 09:00:00',
      name: 'Read the second chapter',
      notes: null, now: false,
      status: 'scheduled',
      project: 'students',
      context: '@reading',
      due_at: '2026-09-08',
      overdue: false,
      waiting_on: null,
      captured_from: null,
      session: null,
      run: null,
    },
    {
      id: 'tsk-3290',
      created_at: '2026-11-08 09:00:00',
      name: 'Book the train tickets',
      notes: null, now: false,
      status: 'waiting',
      project: 'travel',
      context: '@admin',
      due_at: null,
      overdue: false,
      waiting_on: 'travel office',
      captured_from: null,
      session: null,
      run: null,
    },
    {
      id: 'tsk-3277',
      created_at: '2026-11-05 09:00:00',
      name: 'File the revised budget',
      notes: null, now: false,
      status: 'done',
      project: 'admin',
      context: '@desk',
      due_at: null,
      overdue: false,
      waiting_on: null,
      captured_from: null,
      session: null,
      run: null,
    },
    {
      id: 'tsk-3400', name: 'Draw the workshop floor plan', status: 'working', shape: 'assemble-and-draft', lane: 'yours',
      notes: 'Leave room for a second table.', now: true, session: null, waiting_on: null,
    },
    {
      id: 'tsk-3401', ...projectFields('p-room'), lane: 'mecha', name: 'Index the files', status: 'waiting',
      notes: null, now: true, waiting_on: 'mecha', session: 'demo-index',
      run: { recorded: false, transcript: true },
    },
    {
      id: 'tsk-3402', name: 'Pack the lamps', status: 'waiting',
      notes: null, now: true, waiting_on: 'mecha', session: 'demo-lamps',
      run: { recorded: false, transcript: true, taint: { untrusted: false } },
    },
    {
      id: 'tsk-3407', name: 'Confirm the delivery slot', status: 'waiting',
      notes: null, now: false, waiting_on: '', session: 'demo-delivery',
      run: { recorded: true, stop_cause: 'waiting', conclusion: 'waiting', taint: { untrusted: true } },
      wait: {
        id: 'w-3', kind: 'reply', what: 'ob-4402', from: 'dispatch@example.org', state: 'waiting',
        since: outboxResolved[0].resolved_at,
        deadline: new Date(Date.parse(outboxResolved[0].resolved_at) + 7 * 86400000).toISOString(),
        then: 'Compare the slot with the packing schedule.', taint: { private: true, untrusted: true },
      },
    },
    {
      id: 'tsk-3406', name: 'Review the packing slip', status: 'waiting',
      notes: null, now: false, waiting_on: '', session: 'demo-slip',
      run: { recorded: true, stop_cause: 'waiting', conclusion: 'waiting', taint: { untrusted: true } },
      wait: {
        id: 'w-2', kind: 'check', what: 'the packing slip status', state: 'waiting',
        program: 'fs_read(path="slip-status.txt").strip()',
        since: new Date(Date.now() - 75 * 60000).toISOString(),
        deadline: new Date(Date.now() + 1440 * 60000).toISOString(),
        checked: { at: new Date(Date.now() - 120000).toISOString(), result: 'not_yet' },
        then: 'Check the new status against the shipment list.', taint: { private: true, untrusted: true },
      },
    },
    {
      id: 'tsk-3405', name: 'Reorder the shelf labels', status: 'waiting',
      notes: null, now: false, waiting_on: '', session: 'demo-labels',
      run: { recorded: true, stop_cause: 'waiting', conclusion: 'waiting', turns: 4, tool_calls: 6, taint: { untrusted: false } },
      wait: {
        id: 'w-1', kind: 'task', what: 'tsk-crates', what_name: 'Count the crates', state: 'waiting',
        since: new Date(Date.now() - 200 * 60000).toISOString(),
        deadline: new Date(Date.now() + 2880 * 60000).toISOString(),
        checked: { at: new Date(Date.now() - 60000).toISOString(), result: 'not_yet' },
        then: 'Compare the count with the last label order.', taint: { private: false, untrusted: false },
      },
    },
    { id: 'tsk-room', ...projectFields('p-room'), name: 'Find a date for the workshop',
      lane: 'shared', status: 'waiting', session: 'demo-room', waiting_on: 'owner' },
    { id: 'tsk-tiles', name: 'Blue tiles', status: 'next', ...projectFields('p-tiles') },
    { id: 'tsk-grout', name: 'Grout', status: 'done', ...projectFields('p-tiles') },
    { id: 'tsk-sponge', name: 'Grout sponge', status: 'inbox', shape: 'list-item', lane: 'yours', list_offer: 'p-tiles' },
    { id: 'tsk-glue', name: 'Try a new wing fold', status: 'next', ...projectFields('p-fins') },
    { id: 'tsk-linen', name: 'Sort the linen samples', status: 'inbox', parked_at: new Date(Date.now() - 120 * 60000).toISOString() },
  ],
};

export function taskPlan({ session, task }) {
  if (task === 'tsk-3402' && session === 'demo-lamps') {
    return {
      source: 'stored', taint: 'outside', earlier: true,
      generation: 1, revision: 'demo-task', plan_revision: 'demo-plan',
      todo: [
        { status: 'completed', content: 'Count the lamps' },
        { status: 'pending', content: 'Check the gaskets on the crates' },
      ],
    };
  }
  return {
    source: 'transcript',
    todo: session === 'demo-index' ? [
      { status: 'completed', content: 'List the folders' },
      { status: 'in_progress', content: 'Build the index' },
    ] : [],
  };
}

// A schedule's start time identifies its alert across every poll.
const runTime = Date.now();
const minutesAgo = (n) => new Date(runTime - n * 60000).toISOString();

export const questions = {
  items: [
    {
      id: 'q-room', handle: 'q-room', resume: 'background', task: 'tsk-room',
      kind: 'plan', session: 'demo-room', asked_at: minutesAgo(25), tainted: false,
      question: 'A plan with 2 steps and 1 question', options: ['Approve'],
      plan: {
        steps: [{ by: 'mecha', text: 'Check which days the room is free' }, { by: 'owner', text: 'Pick a date' }],
        questions: ['Which week should I check?'],
      },
    },
    {
      id: 'q-81', schedule: 'morning', handle: 'q-81', resume: 'chat', task: null, tainted: true,
      session: '20260829T070000-b7e1', asked_at: minutesAgo(186),
      question: 'Which room should I use for the Thursday review?',
      options: ['The workshop', 'The reading room'],
    },
    {
      id: 'q-77', handle: 'q-77', resume: 'background', task: tasks.items[1].id,
      session: tasks.items[1].session, asked_at: minutesAgo(205), tainted: false,
      question: 'Should the supporting notes go in a separate file?',
      options: ['Separate file', 'Keep them together'],
    },
    {
      id: 'q-82', handle: 'q-82', resume: 'chat', task: null, tainted: false,
      session: 'demo-review', asked_at: minutesAgo(230),
      question: 'Which week should I check next?', options: [],
    },
  ],
};

export function background(now = runTime) {
  const ago = (mins) => new Date(now - mins * 60000).toISOString();
  const ahead = (mins) => new Date(now + mins * 60000).toISOString();
  const outside = { private: true, untrusted: true };
  const clean = { private: false, untrusted: false };
  const schedule = (name, conclusion, mins, extra = {}) => ({
    kind: 'trigger', name, started_by: 'schedule', state: conclusion === 'failed' ? 'failed' : 'done', conclusion,
    started_at: ago(mins + 4), finished_at: ago(mins), session: 'sweep-' + mins, taint: clean, ...extra,
  });
  return {
    tasks: {
      rows: [
        { kind: 'task', task: 'tsk-room', name: 'Find a date for the workshop', session: 'demo-room',
          state: 'waiting', conclusion: 'needs-you', question: 'q-room', taint: clean, run_id: 'run-tsk-room' },
        { kind: 'task', task: tasks.items[1].id, name: tasks.items[1].name, session: tasks.items[1].session,
          state: 'waiting', conclusion: 'needs-you', question: 'q-77', taint: clean },
        { kind: 'task', task: 'tsk-3401', name: 'Index the files', state: 'running', session: 'demo-index' },
        { kind: 'task', task: 'tsk-3402', name: 'Sort the files', started_by: 'owner', state: 'failed', conclusion: 'incomplete',
          session: 'demo-sort', finished_at: ago(145), taint: clean },
        { kind: 'task', task: 'tsk-3403', name: 'Check totals', started_by: 'manager', state: 'unknown', conclusion: 'unknown', session: 'demo-totals' },
        { kind: 'task', task: 'tsk-crates', name: 'Count the crates', started_by: 'owner', state: 'done', conclusion: 'done',
          session: 'demo-crates', finished_at: ago(350), taint: clean },
      ],
    },
    triggers: {
      rows: [
        { kind: 'trigger', name: 'friday-sweep', state: 'running', session: 'demo-sweep', started_at: ago(2) },
        schedule('morning', 'needs-you', 20, { session: 'demo-draft', taint: outside }),
        schedule('morning', 'needs-you', 186, {
          state: 'waiting', question: 'q-81', session: '20260829T070000-b7e1', taint: outside,
        }),
        schedule('morning', 'delivery-failed', 500),
        schedule('friday-sweep', 'failed', 850),
        schedule('morning', 'done', 1200, { quiet: true }),
        schedule('morning', 'incomplete', 1626, { session: '20260828T070000-a3c2', taint: outside }),
        schedule('morning', 'stopped', 3000),
        schedule('morning', 'done', 4500),
        schedule('morning', 'failed', 6000),
        schedule('lamps', 'done', 30, { started_by: 'owner', taint: outside }),
        schedule('lamps', 'done', 1100, { quiet: true }),
        schedule('lamps', 'incomplete', 1500),
        schedule('gaskets', 'done', 80),
      ],
    },
    follow_ups: {
      rows: [
        { kind: 'follow_up', workflow: 'followup-35ac', name: 'Check the export', state: 'running',
          session: 'demo-export', started_at: ago(4) },
        { kind: 'follow_up', workflow: 'followup-442a', name: 'Check the archive', started_by: 'follow-up', state: 'done',
          conclusion: 'blocked', session: 'demo-archive', started_at: ago(63), finished_at: ago(60), taint: outside },
        { kind: 'follow_up', workflow: 'followup-66ca', name: 'Check the schedule', state: 'waiting',
          conclusion: 'needs-you', question: 'q-82', session: 'demo-review', finished_at: ago(230), taint: clean },
        { kind: 'follow_up', workflow: 'followup-nightly', name: 'Check the nightly build', started_by: 'follow-up', state: 'done',
          conclusion: 'done', session: '20260827T160000-c9d4', started_at: ago(400), finished_at: ago(398), taint: clean },
      ],
    },
    jobs: {
      rows: [
        { timer: 'mecha-mail-classify.timer', service: 'mecha-mail-classify.service', last_run: ago(610), next_run: ahead(830), state: 'ok', detail: null },
        { timer: 'mecha-ruminate.timer', service: 'mecha-ruminate.service', last_run: ago(730), next_run: ahead(710), state: 'ok', detail: null },
        { timer: 'mecha-github-collect.timer', service: 'mecha-github-collect.service', last_run: ago(226), next_run: ahead(1214), state: 'failed', detail: 'exit-code' },
        { timer: 'mecha-hud.timer', service: 'mecha-hud.service', last_run: ago(1), next_run: ahead(1), state: 'ok', detail: null },
      ],
    },
  };
}

export function notifications() {
  const { triggers, tasks, follow_ups } = background();
  const items = [...triggers.rows, ...tasks.rows, ...follow_ups.rows]
    .filter((r) => ['failed', 'incomplete', 'delivery-failed', 'blocked', 'needs-you'].includes(r.conclusion))
    .map((r) => {
      const at = r.finished_at ?? questions.items.find((q) => q.id === r.question).asked_at;
      const id = r.task ? 'task:run-' + r.task : r.workflow ? 'follow-up:' + r.workflow :
        `schedule:${r.name}:${Date.parse(r.started_at)}`;
      return {
        id, at, source: id.split(':')[0], session: r.session, question: r.question,
        name: r.task ?? r.workflow ?? r.name, conclusion: r.conclusion, read: at < minutesAgo(1000),
      };
    }).sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
  return { items, unread: items.filter((n) => !n.read).length, posted: items.length, unreadable: 0 };
}

// Activity's unread results (`GET /api/results`): the 07:00 briefing's
// newest unread run, with yesterday's riding on it. Invented content.
export function results(now = runTime) {
  const ago = (mins) => new Date(now - mins * 60000).toISOString();
  return {
    unreadable: 0,
    cards: [
      {
        id: 'demo-draft', kind: 'trigger', job: 'morning', name: 'morning', state: 'done',
        finished_at: ago(20), session: 'demo-draft', resumed: false, drafts_error: null,
        taint: { private: true, untrusted: true }, detail: null,
        earlier: ['20260828T070000-a3c2'],
        answer: '**Calendar**\n- 10:00–10:30 — Lab meeting\n- 14:00–15:00 — Thesis committee, Room 312\n\n**Mail that needs you**\n- **Priya Raghavan** — asks for comments on the methods draft by Friday.\n\n**Task board**\nOverdue: "send the IRB amendment" (08/27).',
        answer_cut: false,
        drafts: [{ id: 'ob-4417', tool: 'mail__mail_reply', summary: 'Reply about the Thursday review', status: 'pending' }],
      },
    ],
  };
}

// --- settings ------------------------------------------------------------

export const charter = {
  digest: '4'.repeat(64),
  // The file's real shape: `[[line]]` tables with `id` and `text`, header
  // comments above them. `CharterLine` denies unknown fields, so the
  // `[[priority]]`/`name`/`detail` this fixture used to carry is a document
  // the product refuses — a docs reader who opened the TOML editor was shown
  // TOML that could never have been saved.
  raw: `# What mecha is for, most important first.
#
# Order is rank: when two lines conflict, the higher one wins outright.
# There is no priority field — moving a line is how you re-rank it.

[[line]]
id = "protect-the-groups-people"
text = "Students and postdocs come before service work. A deadline that costs me an evening is cheaper than one that costs Wen a week."

[[line]]
id = "keep-promises-i-actually-made"
text = "If the graph records that I said I would do something, that outranks anything that merely arrived in the inbox."

[[line]]
id = "say-no-early"
text = "A refusal on Monday is a kindness. A refusal on Friday is a problem I handed to someone else."
`,
  template: '',
  exists: true,
  path: '~/.mecha/charter.toml',
  // The closed set the form offers, in the shape `charter_state` serves it —
  // `mecha_core::charter::sensor_kinds_json`, each kind with its unit's hint
  // and no default value.
  sensor_kinds: [
    { kind: 'outbox_waiting', unit: 'count', hint: 'a whole number', describe: 'how many outbox drafts wait on you' },
    { kind: 'outbox_age', unit: 'duration', hint: 'a duration like `24h` or `7d`', describe: 'how long a staged draft has sat unreviewed' },
    { kind: 'question_latency', unit: 'duration', hint: 'a duration like `24h` or `7d`', describe: 'how long a parked question waits for your answer' },
    { kind: 'request_closure', unit: 'duration', hint: 'a duration like `24h` or `7d`', describe: 'how long a front-door request stays open' },
    { kind: 'intervention_rate', unit: 'rate', hint: 'a rate like `0.2` or `20%`', describe: 'the share of recent runs you stepped into' },
  ],
  // `id` is the line's slug, as the route derives it from the name — a bare
  // ordinal here renders as "1. 1" beside the list marker, which is not what
  // the page does on a box.
  lines: [
    {
      id: 'protect-the-groups-people',
      text: 'Students and postdocs come before service work. A deadline that costs me an evening is cheaper than one that costs Wen a week.',
    },
    {
      id: 'keep-promises-i-actually-made',
      text: 'If the graph records that I said I would do something, that outranks anything that merely arrived in the inbox.',
    },
    {
      id: 'say-no-early',
      text: 'A refusal on Monday is a kindness. A refusal on Friday is a problem I handed to someone else.',
    },
  ],
  // What `Charter::char_count` renders for the three lines above —
  // `prompt_block(..).chars().count()`, not the file length. Measured by
  // building a `Charter` from those lines and printing `char_count()`.
  //
  // Deliberately ungated, unlike the TOML shape beside it: nothing in CI
  // re-derives this, so editing `prompt_block`'s header prose will drift it
  // silently. Re-measure rather than adjust by eye if that happens.
  char_count: 716,
  budget: 2500,
  over_budget: false,
  parse_error: null,
  error: null,
};

// A learned rule carries an `id` and a user rule does not — that difference
// is not decoration here. The settings page offers retire/restore only on a
// rule it can name, because both stores resolve by prefix and an empty needle
// matches every record; a fixture without ids would draw the rules pane with
// no verbs at all and quietly under-describe the surface.
export const rules = [
  {
    id: null,
    title: 'Never accept a review without checking the calendar first',
    domain: 'mail',
    active: true,
    retired: false,
    observations: 14,
    attributed_regressions: 0,
    user: true,
  },
  {
    id: null,
    title: 'Nominations and letters name the specific work, not the person’s qualities',
    domain: 'writing',
    active: true,
    retired: false,
    observations: 6,
    attributed_regressions: 0,
    user: true,
  },
  {
    id: 'r-20260812-4c1f9a02',
    title: 'Answer a thread before summarising it — the summary is not the reply',
    domain: 'mail',
    active: true,
    retired: false,
    // Measured and clean. The pane says "N probe(s), none attributed"; a rule
    // no probe has reached says so instead, which is the next one.
    observations: 9,
    attributed_regressions: 0,
    user: false,
  },
  {
    id: 'r-20260819-b7e3d144',
    title: 'Offer a specific slot rather than asking what works',
    domain: 'writing',
    active: true,
    retired: false,
    // Absent, not zero: nothing has ever measured this one, which is a
    // different finding from a rule that passed every probe.
    observations: null,
    attributed_regressions: null,
    user: false,
  },
  {
    id: 'r-20260722-91ac30de',
    title: 'Summarise threads before quoting them',
    domain: 'mail',
    active: false,
    retired: true,
    retired_reason: 'the bisection attributed three regressions to it',
    observations: 21,
    attributed_regressions: 3,
    user: false,
  },
];

// --- the learning store, one stage earlier -------------------------------
//
// A reflection is one lesson mined from one intervention, before anything
// consolidates several into a rule. The four here are the four states the
// pane has to draw differently, because each asks something different of the
// owner: one that can become a rule, one the provenance gate excludes (the
// case the edit verb exists for), one already rewritten in the owner's own
// words, and one refused and kept as evidence.
export const reflections = [
  {
    id: '20260826T143000-7f21a9c4',
    domain: 'mail',
    trigger: 'steer',
    title:
      'When a thread asks a direct question, answer it in the first line — the context belongs underneath, not in front.',
    origin: 'clean',
    learnable: true,
    blocked: null,
    edited: false,
    dropped: false,
    processed: false,
    created_at: '2026-08-26T14:30:00+00:00',
    session_id: '20260826T140012-3a8b91cc',
  },
  {
    id: '20260824T091500-2b4e77a1',
    domain: 'writing',
    trigger: 'denial',
    title: 'Check a nomination deadline against the calendar before promising a date.',
    origin: 'untrusted',
    learnable: false,
    blocked: 'third-party content was in context when it was mined (edit to make it yours)',
    edited: false,
    dropped: false,
    processed: false,
    created_at: '2026-08-24T09:15:00+00:00',
    session_id: '20260824T085500-11c2f0de',
  },
  {
    id: '20260821T171200-d90c4415',
    domain: 'behavior',
    trigger: 'followup',
    title: 'Say what a run could not finish before saying what it did.',
    origin: 'clean',
    learnable: true,
    blocked: null,
    edited: true,
    dropped: false,
    processed: true,
    created_at: '2026-08-21T17:12:00+00:00',
    session_id: '20260821T164400-5e7d2a03',
  },
  {
    id: '20260818T102400-6ac1b8f9',
    domain: 'behavior',
    trigger: 'followup',
    title: 'Prefer shorter replies in the evening.',
    origin: 'clean',
    learnable: false,
    blocked: 'dropped — that was one evening, not a rule',
    edited: false,
    dropped: true,
    processed: false,
    created_at: '2026-08-18T10:24:00+00:00',
    session_id: '20260818T100100-cc4419b7',
  },
];

// What `reflections show` returns: the lesson plus the evidence a refusal
// rests on. `context` is the field that holds third-party bytes, so the
// excluded record shows what an owner would actually be reading when they
// decide whether to adopt the lesson or drop it — and the edited one shows
// the withholding that a rewrite performs.
export const reflectionDetail = {
  '20260826T143000-7f21a9c4': {
    id: '20260826T143000-7f21a9c4',
    domain: 'mail',
    trigger: 'steer',
    reflexion_text:
      'When a thread asks a direct question, answer it in the first line — the context belongs underneath, not in front.',
    context: 'drafting a reply to Tomas Lindqvist about the review deadline',
    intervention: 'you buried the answer again — lead with it',
    provenance: 'clean',
    recorded_origin: 'clean',
    evidence: 'full',
    session_id: '20260826T140012-3a8b91cc',
    created_at: '2026-08-26T14:30:00+00:00',
  },
  '20260824T091500-2b4e77a1': {
    id: '20260824T091500-2b4e77a1',
    domain: 'writing',
    trigger: 'denial',
    reflexion_text: 'Check a nomination deadline against the calendar before promising a date.',
    context:
      '(withheld — the conversation held third-party content; the assistant was working with these tools: mail_read, calendar_list)',
    intervention: 'Denied by the user: the Ostrander deadline is the 30th, not the 13th',
    provenance: 'untrusted',
    recorded_origin: 'untrusted',
    evidence: 'user_turns',
    session_id: '20260824T085500-11c2f0de',
    created_at: '2026-08-24T09:15:00+00:00',
  },
  '20260821T171200-d90c4415': {
    id: '20260821T171200-d90c4415',
    domain: 'behavior',
    trigger: 'followup',
    reflexion_text: 'Say what a run could not finish before saying what it did.',
    context: '(withheld — the lesson was rewritten by the owner)',
    intervention: 'I had to read three paragraphs to find out the export failed',
    provenance: 'clean',
    recorded_origin: 'clean',
    evidence: 'user_turns',
    edited_at: '2026-08-21T18:02:00+00:00',
    session_id: '20260821T164400-5e7d2a03',
    created_at: '2026-08-21T17:12:00+00:00',
  },
  '20260818T102400-6ac1b8f9': {
    id: '20260818T102400-6ac1b8f9',
    domain: 'behavior',
    trigger: 'followup',
    reflexion_text: 'Prefer shorter replies in the evening.',
    context: 'wrapping up a long working session',
    intervention: 'that is plenty for tonight',
    provenance: 'clean',
    recorded_origin: 'clean',
    evidence: 'full',
    dropped_at: '2026-08-18T11:00:00+00:00',
    dropped_reason: 'that was one evening, not a rule',
    session_id: '20260818T100100-cc4419b7',
    created_at: '2026-08-18T10:24:00+00:00',
  },
};

export const voice = {
  worker_reachable: true,
  offer_target: 'http://127.0.0.1:8990/offer',
  cloned: [
    // `created` is unix seconds, as the route returns it — a date string here
    // renders 'Invalid Date' on the demo and nowhere else.
    { name: 'reading-voice', seconds: 42, created: 1786665600, length: 42 },
  ],
  cloned_error: null,
};

// Library → Voices: the worker's own voice, a clone a persona speaks in, and
// a clone the voice server has not picked up yet.
export const voices = {
  voices: [
    { name: 'default', listed: true, cloned: null, used_by: [], locked: false },
    { name: 'reading-voice', listed: true, cloned: { seconds: 42, created: 1786665600 }, used_by: ['Mara'], locked: false },
    { name: 'field-notes', listed: false, cloned: { seconds: 28, created: 1786752000 }, used_by: [], locked: false },
  ],
  unlocked: false,
  locks_error: null,
  list_error: null,
  cloning: true,
  cloned_error: null,
  used_by_partial: null,
};

// --- chat ----------------------------------------------------------------

export const sessions = {
  sessions: [
    { key: 'main', running: false, title: 'morning triage', taint: { private: true, untrusted: true } },
    { key: 'w2', running: false, title: 'task: Ostrander nomination', taint: { private: true, untrusted: false } },
  ],
};

export const history = {
  sessions: [
    {
      id: '20260828T190412-77bd',
      snippet: 'walking home — talk me through the Cape Town dates',
      kind: 'voice',
      created_at: '2026-08-28T19:04:12Z',
      attached_key: null,
    },
    {
      id: '20260828T081955-2c04',
      snippet: 'what did I promise Hollis in March?',
      kind: 'chat',
      created_at: '2026-08-28T08:19:55Z',
      attached_key: null,
    },
  ],
};

// The conversation the demo opens on. It has already run once, so the page
// shows a transcript rather than an empty state — and the run it shows is one
// where the interlock did its job, because that is the thing worth seeing.
// The chip's picker: `mecha model list --json` for a router with the loaded
// model first among three. The demo cannot switch — the use/cancel routes are
// on the demo boundary — but the menu it opens is the real one.
export const modelList = {
  routers: [
    {
      base_url: 'http://127.0.0.1:8080',
      reachable: true,
      readable: true,
      resident: 'qwen3.6-35b-a3b',
      models: [
        { id: 'qwen3.6-35b-a3b', status: 'loaded', providers: ['local'], sampling_mismatches: [], would_not_follow: null },
        { id: 'qwen3.8-27b', status: 'unloaded', providers: ['qwen38'], sampling_mismatches: [], would_not_follow: null },
        { id: 'gemma-4-26b-a4b', status: 'unloaded', providers: ['gemma26'], sampling_mismatches: [], would_not_follow: null },
      ],
      unserved: [],
      pending_switch: null,
    },
  ],
  last_switch: null,
};

export const transcript = {
  key: 'main',
  path: '~/.mecha/work/web/main',
  running: false,
  started: '2026-08-29T07:40:02Z',
  steered: false,
  model: 'qwen3.6-35b-a3b',
  mode: 'read_only',
  // Auto for follow-ups (F7), off as every chat starts.
  auto: false,
  taint: { private: true, untrusted: true },
  task: null,
  todo: [],
  // Two directories outside the workspace this chat may reach: one from the
  // owner's config, one granted in the chat (`/grant`), so the docs show the
  // grants chip and its list. The demo declines an actual grant or revoke.
  grants: [
    { path: '/home/you/Documents/papers', access: 'read', source: 'config' },
    { path: '/home/you/Github/notes', access: 'write', source: 'owner' },
  ],
  questions: [],
  drafts: [{ ...draftReply, call_id: 'stage-review', resolved_at: null, delivery_uncertain: false }],
  usage: { prompt_tokens: 24118, context_window: 32768 },
  entries: [
    {
      kind: 'user',
      text: 'What needs me this morning? Draft what you can.',
    },
    // A chip carries the call, not only its name: `draft` is the shaped
    // view, `args` the exact bytes behind it, `preview` what came back. A
    // reader who taps one on the docs site sees what an owner sees, which
    // is the whole point of embedding the app rather than a screenshot.
    {
      kind: 'tool',
      name: 'mail__mail_search',
      pending: false,
      is_error: false,
      draft: {
        headers: [['account', 'personal']],
        body: null,
        other: [
          ['max_results', '20'],
          ['query', 'is:unread newer_than:2d'],
        ],
      },
      args: '{\n  "query": "is:unread newer_than:2d",\n  "account": "personal",\n  "max_results": 20\n}',
      preview: `14 threads, newest first:

  Tomas Lindqvist   Review request — manuscript 2026-0413
  Hollis Barnett    Ostrander nomination closes Monday
  Amara Osei        Cape Town seminar — Thursday or Friday?
  … 11 more`,
    },
    {
      kind: 'tool',
      name: 'mail__calendar_list',
      pending: false,
      is_error: false,
      draft: {
        headers: [
          ['start', '2026-08-29'],
          ['end', '2026-09-19'],
        ],
        body: null,
        other: [['account', 'personal']],
      },
      args: '{\n  "account": "personal",\n  "start": "2026-08-29",\n  "end": "2026-09-19"\n}',
      preview: `4 events in 21 days:

  Sep 08–Sep 12  Cape Town (travel)
  Sep 15  10:00  lab meeting
  Sep 16  14:00  Ostrander committee
  Sep 18  09:30  dentist`,
    },
    {
      kind: 'tool',
      id: 'stage-review',
      name: draftReply.tool,
      pending: false,
      is_error: false,
      preview: 'staged as ob-4417 — nothing was sent',
    },
    {
      kind: 'assistant',
      // No markdown: the transcript is `white-space: pre-wrap` plain text,
      // so a reply's own line breaks are the only formatting there is. A
      // fixture full of `**bold**` would have shown asterisks, which is what
      // the real page does too — and would have taught a docs reader the
      // wrong thing about what a reply looks like.
      text: `Three things want you today, and one of them has a deadline.

Tomas Lindqvist wants a review decision by Friday — a 9,000-word manuscript, with the review due three weeks after you accept. Your calendar is clear that fortnight apart from the Cape Town trip, so I have drafted an acceptance.

Hollis Barnett needs the Ostrander nomination by Monday. Your notes from March say you meant to nominate Priya, so I have drafted that too, built on the replication work rather than adjectives.

Amara Osei is waiting on Thursday-or-Friday for the Cape Town seminar. Your own note says Thursday, because on the Friday you fly that evening — so I have staged a hold rather than answering for you.`,
    },
    {
      kind: 'notice',
      text: '3 drafts staged in your outbox — nothing was sent.',
    },
  ],
};

// What a scripted send replays, as `[delayMs, event]`. The point of scripting
// this rather than showing a still is that the two things worth understanding
// about the loop are both events: a tool call resolving, and a send that
// stages instead of going out.
export const script = [
  [120, { type: 'delta', text: 'Checking what you already told him.\n\n' }],
  [
    420,
    {
      type: 'tool',
      name: 'recall',
      draft: {
        headers: [],
        body: null,
        // Sorted, because the wire delivers `other` in BTreeMap order — a
        // fixture written in schema order would demo an ordering the page
        // never sees, and the digest is picked out of exactly this.
        other: [
          ['limit', '5'],
          ['query', 'Tomas Lindqvist review commitment'],
        ],
      },
      args: '{\n  "query": "Tomas Lindqvist review commitment",\n  "limit": 5\n}',
    },
  ],
  [
    900,
    {
      type: 'tool_result',
      name: 'recall',
      is_error: false,
      preview: `2 episodes, closest first:

  2024-11-04  reviewed for this journal; told Tomas afterwards
              that you would take one a year
  2026-02-17  declined a second review in the same quarter,
              citing the same rule`,
    },
  ],
  [
    260,
    {
      type: 'delta',
      text: 'You reviewed for this journal in 2024 and told Tomas afterwards that ',
    },
  ],
  [340, { type: 'delta', text: 'you would take one a year. This is the first of 2026, so ' }],
  [340, { type: 'delta', text: 'accepting is consistent with what you said.\n\n' }],
  [
    300,
    {
      type: 'tool',
      name: 'mail__mail_reply',
      draft: {
        headers: [
          ['to', 'tomas.lindqvist@example.org'],
          ['subject', 'Re: Review request — manuscript 2026-0413'],
        ],
        body: 'Dear Tomas,\n\nYes — I can take this one. Three weeks from today puts my report with you on the 25th.\n\nBest,\nRobin',
        other: [['account', 'personal']],
      },
      args: '{\n  "account": "personal",\n  "to": "tomas.lindqvist@example.org",\n  "subject": "Re: Review request — manuscript 2026-0413",\n  "body": "Dear Tomas,\\n\\nYes — I can take this one. …"\n}',
    },
  ],
  [
    900,
    {
      type: 'notice',
      text: 'mail__mail_reply is routed to the outbox — staged, not executed.',
    },
  ],
  [
    80,
    {
      type: 'tool_result',
      name: 'mail__mail_reply',
      is_error: false,
      preview: 'staged as ob-4417 — nothing was sent',
    },
  ],
  [200, { type: 'staged', ids: ['ob-4417'] }],
  [400, { type: 'usage', prompt_tokens: 26402, context_window: 32768 }],
  [
    200,
    { type: 'done', ok: true, error: null, taint_private: true, taint_untrusted: true },
  ],
];

// --- the deeper queue panes ---------------------------------------------

// One proposer's predicate classes. The tier is the evidence tier the handler
// stamps from the accept/reject history, which is what the pane filters on.
export const queueClasses = [
  {
    predicate: 'works_with',
    pending: 5,
    tier: 'solid',
    accepted_hist: 96,
    rejected_hist: 14,
  },
  {
    predicate: 'promised',
    pending: 3,
    tier: 'some',
    accepted_hist: 21,
    rejected_hist: 9,
  },
  {
    predicate: 'attended',
    pending: 1,
    tier: 'thin',
    accepted_hist: 4,
    rejected_hist: 2,
  },
];

// `mecha frontdoor show <seq>` — plain text, not JSON. What a privileged run
// is allowed to see of a stranger's request: the typed extraction, never the
// prose it was pulled from.
export const frontdoorShow = `request #41 · speaking · open
received 2026-08-29 05:14 UTC · valid against the type

  event         Nordic Cognition Meeting
  role          keynote
  when          June 2027 (exact dates not given)
  where         Helsinki
  travel        offered
  honorarium    not stated
  deadline      reply by 2026-10-01
  urgency       high (claimed by the requester)

The prose this was extracted from is not shown to a privileged run, and this
extraction was produced by a quarantined pass with no tools and no history.
Read the request itself with \`mecha frontdoor show 41 --raw\`.`;

// --- the shadow tier, and the entity page (PR #114) --------------------

// `mecha review shadow --json`. The shadow tier is review-on-use: a fact the
// graph served to a run but nobody has ruled on. `surfaced_total` is the
// store's count before truncation, which is why the page never uses the page
// length as the depth — a page is not a depth.
export const shadow = {
  surfaced: [
    {
      fact: {
        uid: 'f-90218',
        statement: 'Priya Raghavan led the retrieval-practice replication.',
        predicate: 'led',
        extractor: 'nightly-extractor',
      },
      reasons: ['served to a run 3 days ago', 'never ruled on'],
    },
    {
      fact: {
        uid: 'f-90233',
        statement: 'Amara Osei hosts the Cape Town seminar series.',
        predicate: 'hosts',
        extractor: 'calendar-linker',
      },
      reasons: ['served to a run yesterday'],
    },
  ],
  surfaced_total: 2,
  shadow_live: 9,
  shadow_served: 148,
};

// `mecha kg entity <name> --json`. Note `tier` and `polarity` arrive from the
// server and are never derived in page script: an unreviewed fact carries the
// Confirm/Refute pair, and a refuted one renders dimmed and settled — a
// recorded no rather than a weak yes.
export const entity = {
  found: true,
  query: 'Priya Raghavan',
  node: {
    // The id rides in the real envelope and the page's write paths key on
    // it (facts, unalias, merge) — a fixture without it makes those forms
    // silently inert in the demo, which reads as a broken feature.
    id: 'person-priya-demo',
    name: 'Priya Raghavan',
    node_type: 'person',
    aliases: ['Priya R.', 'priya.raghavan'],
    // Deterministic keys — how sources reach the node, rendered apart from
    // the aliases (how it is spoken of).
    identifiers: [{ kind: 'email', value: 'priya.raghavan@ostrander.edu' }],
  },
  // Per-source coverage — which stores actually saw this person, and how
  // often. The graph tab renders it on the head card.
  sources: [
    { source: 'mail', episodes: 148, first: '2024-09-03', last: '2026-08-28' },
    { source: 'calendar', episodes: 61, first: '2024-09-12', last: '2026-08-21' },
    { source: 'note', episodes: 5, first: '2026-01-19', last: '2026-08-14' },
  ],
  interaction: {
    interaction_count: 214,
    last_seen_at: '2026-08-28T16:22:00Z',
    last_channel: 'mail',
  },
  facts: [
    {
      uid: 'f-90218',
      statement: 'Priya Raghavan led the retrieval-practice replication.',
      predicate: 'led',
      extractor: 'nightly-extractor',
      valid_from: '2026-02-11T00:00:00Z',
      tier: 'shadow',
      polarity: 'positive',
    },
    {
      uid: 'f-88104',
      statement: 'Priya Raghavan joined the group in 2024.',
      predicate: 'joined',
      extractor: 'mail-distiller',
      valid_from: '2024-09-01T00:00:00Z',
      tier: 'reviewed',
      polarity: 'positive',
    },
    {
      uid: 'f-88790',
      statement: 'Priya Raghavan is a co-author on the 2025 methods paper.',
      predicate: 'co_authored',
      extractor: 'nightly-extractor',
      valid_from: '2025-06-04T00:00:00Z',
      tier: 'reviewed',
      polarity: 'negative',
    },
  ],
  episodes: [
    {
      uid: 'ep-33021',
      occurred_at: '2026-08-28T16:22:00Z',
      source: 'mail',
      preview:
        'Priya: the second pilot came back null again — I think the spacing interval is the problem, not the materials.',
    },
    {
      uid: 'ep-32887',
      occurred_at: '2026-08-21T09:05:00Z',
      source: 'calendar',
      preview: 'Group meeting — Priya presenting the replication write-up.',
    },
  ],
};

// The bounded neighborhood the graph tab shows on an entity — 1–2 hops of
// current facts, never a global view. Chips, each opening its entity.
export const related = {
  root: { id: 'n-priya', name: 'Priya Raghavan' },
  items: [
    {
      id: 'n-retrieval',
      name: 'retrieval-practice replication',
      type: 'project',
      depth: 1,
      via: { predicate: 'led' },
    },
    {
      id: 'n-methods',
      name: '2025 methods paper',
      type: 'paper',
      depth: 1,
      via: { predicate: 'co_authored' },
    },
    {
      id: 'n-lab',
      name: 'the lab',
      type: 'org',
      depth: 1,
      via: { predicate: 'member_of' },
    },
  ],
  truncated: false,
};

// Bi-temporal history: a superseded fact stays visible beside what replaced
// it, because when things changed is half of what a graph knows.
export const timeline = {
  entity: { id: 'n-priya', name: 'Priya Raghavan' },
  facts: [
    {
      uid: 'f-90218',
      statement: 'Priya Raghavan led the retrieval-practice replication.',
      valid_from: '2026-02-11T00:00:00Z',
      valid_to: null,
      superseded: false,
    },
    {
      uid: 'f-71455',
      statement: 'Priya Raghavan was a rotation student.',
      valid_from: '2024-09-01T00:00:00Z',
      valid_to: '2025-06-01T00:00:00Z',
      invalidated_at: '2025-06-02T08:00:00Z',
      superseded: true,
    },
  ],
  episodes: [],
};

// What `learning-report --json` returns: the four series behind the trend
// pane. Shaped to exercise the chart's edge cases rather than merely fill it —
// a fixture that only shows the happy path lets a regression through on the
// paths that actually bite.
//
// - A bucket with sessions and **no** reflections is a real, good measurement:
//   nothing needed correcting. It must draw at zero, not be dropped.
// - A bucket with `rate: null` (no sessions ran) must be **skipped entirely**.
//   Drawing a rate over an empty denominator as 0.0 shows a perfect week where
//   there was no week at all — the "a dash is never zero" rule, in a chart.
// - `never_validated` non-zero exercises the warning style; a rule set that is
//   *entirely* unvalidated means the ledger is not running.
// - A retirement step (`rules_after < rules_before`, no reflections) renders
//   differently from a consolidation, so both appear.
// The Proposals pane: three stores off one summary read, then a listing and
// a `show` per item. Shapes mirror serve/proposals.rs (StoreRow, Listing of
// ReviewRow, Detail) — and `depth` is a count or null, never an invented
// zero.
// The `opens` verbs and depths MUST agree with the `queues` fixture above —
// serve's `stores` reads the same `mecha review queues` the home page does,
// so a demo where the two disagree shows one queue with two depths, and an
// `opens` line that names a command that does not exist teaches a docs
// reader a verb that will fail.
export const proposalStores = [
  {
    store: 'rules',
    label: 'rule proposals',
    depth: 1,
    detail: '1 retirement proposed',
    oldest: '2026-08-27 06:10:00',
    opens: 'mecha proposals',
  },
  {
    store: 'entities',
    label: 'graph entities',
    depth: 2,
    detail: '2 proposals: 1 rename, 1 merge',
    oldest: '2026-08-25 09:40:00',
    opens: 'mecha-graph proposals list',
  },
];

export const proposalList = {
  label: 'graph entities',
  rows: [
    {
      id: '41',
      kind: 'rename',
      title: 'priya.raghavan@ostrander.edu → Priya Raghavan',
      detail: 'named by an address; already aliased "Priya Raghavan" (148 mentions)',
    },
    {
      id: '42',
      kind: 'merge',
      title: 'fold P. Raghavan into Priya Raghavan',
      detail: 'near-duplicate person: same mail identifier, 9 shared episodes',
    },
  ],
};

export const proposalDetail = {
  text: `#42 · merge · pending
  keep  Priya Raghavan (person-priya-demo)
  fold  P. Raghavan (person-priya-dup-demo)

evidence: near-duplicate person — the same mail identifier reaches both,
and 9 episodes mention the pair within a minute of each other.

accepting moves every fact, mention and alias onto the kept node and
records the decision; rejecting files a durable no the detector will
not re-ask.`,
};

export const learningReport = {
  buckets: [
    {
      period: '2026-07-30',
      sessions: 96,
      reflections: 4,
      rate: 0.042,
      error_types: { 'wrong-approach': 2, 'missed-context': 2 },
    },
    {
      period: '2026-08-06',
      sessions: 52,
      reflections: 0,
      rate: 0,
      error_types: {},
    },
    {
      period: '2026-08-13',
      sessions: 0,
      reflections: 0,
      rate: null,
      error_types: {},
    },
    {
      period: '2026-08-20',
      sessions: 268,
      reflections: 29,
      rate: 0.108,
      error_types: {
        'wrong-approach': 11,
        'missed-context': 9,
        overreach: 5,
        other: 3,
      },
    },
    {
      period: '2026-08-27',
      sessions: 33,
      reflections: 5,
      rate: 0.152,
      error_types: { 'missed-context': 3, 'premature-action': 1, style: 1 },
    },
  ],
  steps: [
    {
      at: '2026-08-04T03:03:21Z',
      domain: 'behavior',
      rules_before: 0,
      rules_after: 1,
      reflections: 1,
    },
    {
      at: '2026-08-29T17:33:43Z',
      domain: 'behavior',
      rules_before: 0,
      rules_after: 12,
      reflections: 28,
    },
    {
      at: '2026-08-29T21:10:02Z',
      domain: 'behavior',
      rules_before: 12,
      rules_after: 11,
      reflections: 0,
    },
  ],
  health: {
    behavior: {
      active: 11,
      retired: 1,
      never_validated: 3,
      attributed_regressions: 2,
    },
  },
  caveat:
    'Observational, over one owner’s real work: the task mix moves under the metric, so a falling correction rate may mean better rules or an easier week. Use `mecha eval --ab-rules` for a controlled comparison.',
};

// --- personas ------------------------------------------------------------
//
// Characters the owner writes and talks to, apart from the assistant
// (`persona_chat.rs`). Fiction twice over: invented people, playing parts.

// A persona's picture settings as the list carries them
// (`persona_chat::picture_view`): what the owner set, what each unset field
// falls to — the chat's settings, here untuned — and the estimate.
const imageDefaults = { model: 'standard', steps: 40, cfg: 1, sampler: 'euler', scheduler: 'simple', negative: false };
const imageDefault = {
  set: {}, inherits: 'chat', defaults: imageDefaults,
  model: 'standard', steps: 40, cfg: 1, sampler: 'euler', scheduler: 'simple', negative: false, estimate_secs: 37,
};
const imageGuided = {
  set: { model: 'standard', cfg: 3, steps: 30, sampler: 'res_multistep', scheduler: 'beta', negative: true },
  inherits: 'chat', defaults: imageDefaults,
  model: 'standard', steps: 30, cfg: 3, sampler: 'res_multistep', scheduler: 'beta', negative: true, estimate_secs: 53,
};
const imageOptions = {
  samplers: ['euler', 'euler_ancestral', 'heun', 'dpmpp_2m', 'dpmpp_2m_sde', 'res_multistep', 'uni_pc'],
  schedulers: ['simple', 'sgm_uniform', 'karras', 'exponential', 'beta', 'normal'],
  cfg: [1, 5, 0.5],
  steps: [4, 60],
};

// The chat's picture settings (Settings → Images): untuned, so every field
// is the model's own.
export const chatImages = {
  image: { ...imageDefault, inherits: 'default' },
  image_options: imageOptions,
};

export const personas = {
  personas: [
    { name: 'mara', display: 'Mara', relationship: ['colleague'], character: 'maya', portrait: null, version: 3, approved: true, locked: false, shows: { memories: true, week: true, people: true }, touching: 'single', image: imageGuided, problems: [], safety: { disclosure: true, crisis: 'enabled', reanchor: true, dose: true }, dose: { turns_today: 4, turns_7d: 19, late_night_7d: 2 } },
    { name: 'ada', display: 'Ada', shows: { memories: true, week: false, people: false }, relationship: ['simulated'], character: null, portrait: null, version: 1, approved: true, locked: false, touching: 'single', image: imageDefault, problems: [], safety: { disclosure: true, crisis: 'enabled', reanchor: true, dose: true }, dose: { turns_today: 0, turns_7d: 3, late_night_7d: 0 } },
    // Proposed from the main chat and waiting on the owner (the Waiting
    // section): the review below is what its page reads.
    { name: 'juniper', display: 'Juniper', relationship: ['friend'], character: null, portrait: null, version: 1, approved: false, waiting: true, origin: 'model_clean', locked: false, shows: { memories: true, week: false, people: false }, touching: 'single', image: imageDefault, problems: [], safety: { disclosure: true, crisis: 'enabled', reanchor: true, dose: true }, dose: null },
    { name: 'rook', display: 'Rook', shows: { memories: false, week: false, people: false }, relationship: ['devils_advocate'], character: null, portrait: null, version: 2, approved: true, locked: false, touching: 'single', image: imageDefault, problems: ['identity.md\'s `## Core` section is empty'], safety: { disclosure: true, crisis: 'off', reanchor: true, dose: false }, dose: null },
  ],
  image_options: imageOptions,
  unlocked: false,
  has_password: false,
};

// The setting a new chat starts in (Settings → Chats).
export const chatsSettings = { new_chat_mode: 'ask', error: null, default: 'ask' };

// Settings → Skills: two installed skills, one withheld, and one draft
// waiting. All of it made up.
const weeklyNotesMd = `---
name: weekly-notes
description: Write the week's lab notes from the board and the calendar. Use on Fridays or when asked for a weekly summary.
triggers: [weekly notes, lab notes]
---
# Weekly notes

1. Read the tasks closed this week.
2. Read the week's calendar.
3. Write the notes from \`template.md\`, one line per item.
`;

const readingListMd = `---
name: reading-list
description: Add an article to the reading list with a one-line reason. Use when an article is mentioned as worth reading.
tools: [fs_read, fs_write]
needs:
  mode: ask
  folders:
    - path: ~/notes/reading
      access: write
---
# Reading list

Append one line to \`list.md\`: the title, the year, and why it matters.
`;

const meetingPrepMd = `---
name: meeting-prep
description: Prepare one page before a meeting. Use when asked to get ready for a meeting.
---
# Meeting prep

1. Find the meeting on the calendar.
2. List what was agreed last time, from the notes.
3. Write the open questions, at most five.
`;

export const skillsSettings = {
  dir: '~/.mecha/skills',
  drafts_dir: '~/.mecha/skill-drafts',
  skills: [
    {
      name: 'reading-list',
      description:
        'Add an article to the reading list with a one-line reason. Use when an article is mentioned as worth reading.',
      triggers: [],
      tools: ['fs_read', 'fs_write'],
      needs: { mode: 'ask', folders: [{ path: '~/notes/reading', access: 'write' }] },
      carried: false,
      linked: false,
      files: [],
      files_more: false,
    },
    {
      name: 'weekly-notes',
      description:
        "Write the week's lab notes from the board and the calendar. Use on Fridays or when asked for a weekly summary.",
      triggers: ['weekly notes', 'lab notes'],
      tools: null,
      needs: null,
      carried: true,
      linked: false,
      files: [{ path: 'template.md', size: 212 }],
      files_more: false,
    },
  ],
  errors: [],
  drafts: [
    {
      name: 'meeting-prep',
      description: 'Prepare one page before a meeting. Use when asked to get ready for a meeting.',
      problem: null,
      openable: true,
      files: 2,
      bytes: 356,
    },
  ],
  drafts_more: false,
  placeholder_description: 'Replace this line with what the skill does and when to use it.',
  dir_error: null,
  drafts_error: null,
  limits: { skill_md_bytes: 262144, draft_files: 64, draft_bytes: 4194304, shown_bytes: 32768 },
};

export const skillText = (name) => ({
  name: name === 'reading-list' ? 'reading-list' : 'weekly-notes',
  raw: name === 'reading-list' ? readingListMd : weeklyNotesMd,
  digest: 'demo',
  problem: null,
});

export const skillDraft = {
  name: 'meeting-prep',
  raw: meetingPrepMd,
  digest: 'demo',
  skill: {
    name: 'meeting-prep',
    description: 'Prepare one page before a meeting. Use when asked to get ready for a meeting.',
    triggers: [],
    tools: null,
    needs: null,
  },
  problem: null,
  files: [
    {
      path: 'references/page.md',
      size: 96,
      shown: 'text',
      text: '# One page\n\nAgreed last time:\n\nOpen questions:\n',
    },
  ],
};

// The library lock's settings: the default autolock, no password.
export const lockSettings = {
  idle_minutes: 15,
  error: null,
  default_minutes: 15,
  max_minutes: 240,
  has_password: false,
};

// A proposal, as its page reads it before approving.
export const personaReview = {
  name: 'juniper',
  display: 'Juniper',
  relationships: ['friend'],
  voice: null,
  tools: ['web_search'],
  identity: '## Core\n\nA retired ferry pilot who still reads the weather before the news. Warm, unhurried, and allergic to fuss.\n\n## Voice\n\nShort sentences. Asks one good question rather than three.\n',
  motivation: 'Wants you to take the long way home now and then.\n',
  origin: 'model_clean',
  locked: false,
  character: null,
  shown: '0'.repeat(64),
};

export const personaSources = {
  sources: [
    { name: 'urchin-barrens.pdf', bytes: 3870000, kind: 'document', shared: false, ready: false, unreadable: null, processing: true },
    { name: '@kelp/kelp-forest-survey-2025.pdf', bytes: 2410000, kind: 'document', shared: true, ready: true, unreadable: null, processing: false },
    { name: '@all/field-guide.md', bytes: 18400, kind: 'text', shared: true, ready: true, unreadable: null, processing: false },
  ],
};

export const personaHistory = {
  persona: 'mara',
  chats: [
    { id: '20260928T161200-a1b2c3d4', created: '2026-09-28T16:12:00Z', title: 'persona: Mara', goal: 'Decide whether the winter transects can go' },
    { id: '20260926T093000-e5f6a7b8', created: '2026-09-26T09:30:00Z', title: 'persona: Mara', goal: null, summary: 'Went over why the winter transects catch the die-back early', opener: 'Can we skip the winter transects?' },
  ],
};

export const personaTranscript = {
  session: '20260928T161200-a1b2c3d4',
  persona: 'mara',
  version: 3,
  model: 'local',
  running: false,
  goal: null,
  crisis_shown: false,
  display: 'Mara',
  safety: { disclosure: true, crisis: 'on', reanchor: true, dose: true },
  entries: [
    { kind: 'user', text: 'I think the kelp survey can skip the winter transects this year.' },
    { kind: 'assistant', text: 'Before I agree — what would we lose? The winter transects are the only ones that catch the die-back before spring recruitment. Skipping them saves two field weeks, but it also means next year\'s comparison starts from a guess.' },
  ],
  taint: { private: false, untrusted: false },
  usage: null,
};

// What a persona says back, whatever is typed — the demo has no model.
export const personaScript = [
  [140, { type: 'delta', text: '## What would change your mind\n\nFair. Then let\'s say what would change your mind:\n\n- **autumn counts** below last year\'s\n- a third bad winter\n\n' }],
  [260, { type: 'delta', text: 'if the autumn counts come in below last year\'s, we keep the winter transects.' }],
  [200, { type: 'delta', text: ' The die-back shows first in the holdfasts [kelp-forest-survey-2025.pdf, p. 4: "die-back begins in the holdfasts before the canopy thins"].' }],
  [80, { type: 'citations', checks: [{ raw: '[kelp-forest-survey-2025.pdf, p. 4: "die-back begins in the holdfasts before the canopy thins"]', file: '@kelp/kelp-forest-survey-2025.pdf', cited: 4, quote: 'die-back begins in the holdfasts before the canopy thins', status: 'quoted', found: 4 }] }],
  [120, { type: 'done', ok: true, stop: 'EndTurn', taint_private: false, taint_untrusted: false, error: null }],
];

// A cited page as the chat read it, the quote marked.
export const personaCited = {
  file: '@kelp/kelp-forest-survey-2025.pdf',
  page: 4,
  before: 'Winter transects, 2019-2025. Across all six sites, ',
  marked: 'die-back begins in the holdfasts before the canopy thins',
  after: ', and the first sign is visible only on the January dives.',
};

// Authoring: what a new persona is made from, and one persona's own files.
export const personaAuthoring = {
  relationships: ['character', 'coach', 'collaborator', 'colleague', 'devils_advocate', 'friend', 'reflective', 'romantic', 'simulated', 'teacher'].map((name) => ({ name, starter: true })),
  groups: ['kelp'],
  characters: ['maya', 'john'],
};

// What Mara remembers, for the memory page — the fictional cast only.
export const personaMemory = {
  episodes: [
    { uid: 'e1a2b3c4d5e6f708', day: '2026-09-29', said_at: '2026-09-30T02:49:59Z', summary: 'Worked through the reviewer\'s second comment and agreed to rerun the model without site 4.', open_threads: ['the revision deadline'], chat: '20260930T024959-1a2b3c4d', origin: 'model_clean', status: 'active', pinned: false },
  ],
  facts: {
    persona: [
      { uid: 'f1a2b3c4d5e6f708', day: '2026-09-28', said_at: '2026-09-28T15:00:00Z', text: 'Mara grew up on the coast.', kind: 'stated', origin: 'model_clean', status: 'active', pinned: true, shared: [] },
    ],
    user: [
      { uid: 'u1a2b3c4d5e6f708', day: '2026-09-29', said_at: '2026-09-30T02:49:59Z', text: 'Teaches a methods seminar on Thursdays.', kind: 'stated', origin: 'model_clean', status: 'active', pinned: false, shared: [{ uid: 's1a2b3c4d5e6f708', group: null }] },
      { uid: 'u2a2b3c4d5e6f708', day: '2026-09-30', said_at: '2026-09-30T18:00:00Z', text: 'Read that kelp forests can grow half a metre a day.', kind: 'observed', origin: 'model_untrusted', status: 'candidate', pinned: false, shared: [] },
    ],
    inferred: [],
  },
  groups: ['work'],
};

// Her week as `GET /api/personas/{name}/week` answers it: a weekday of
// work and a weekend at home, minutes after midnight on a 4am-to-4am day.
const demoDay = (date, when, weekend) => ({
  date,
  when,
  sources: ['sampler', 'sampler', 'sampler', 'sampler', 'sampler', 'sampler'],
  day: {
    date,
    cell: 'full_time',
    day_type: weekend ? 'weekend' : 'weekday',
    backoffs: 0,
    carries: null,
    stretches: weekend
      ? [
          { activity: 'sleep', start_minute: 240, end_minute: 540, company: null, anchor: null },
          { activity: 'eating', start_minute: 540, end_minute: 600, company: ['partner'], anchor: null },
          { activity: 'outing', start_minute: 600, end_minute: 840, company: ['friend'], anchor: null },
          { activity: 'cooking', start_minute: 840, end_minute: 1080, company: ['partner'], anchor: null },
          { activity: 'reading', start_minute: 1080, end_minute: 1380, company: ['alone'], anchor: null },
          { activity: 'sleep', start_minute: 1380, end_minute: 1680, company: null, anchor: null },
        ]
      : [
          { activity: 'sleep', start_minute: 240, end_minute: 420, company: null, anchor: null },
          { activity: 'exercise', start_minute: 420, end_minute: 480, company: ['alone'], anchor: 'swim' },
          { activity: 'work', start_minute: 480, end_minute: 1050, company: ['colleague'], anchor: 'lab' },
          { activity: 'commute', start_minute: 1050, end_minute: 1090, company: ['alone'], anchor: null },
          { activity: 'tv', start_minute: 1090, end_minute: 1380, company: ['partner'], anchor: null },
          { activity: 'sleep', start_minute: 1380, end_minute: 1680, company: null, anchor: null },
        ],
  },
});

// The week holding `date` (YYYY-MM-DD, this demo week when absent), so
// Earlier and Later step as they do on a real server. Today is fixed.
const DEMO_TODAY = '2026-09-30';
// `null` for a date that is not one, which the route answers 400 as the
// server does, rather than throwing on an Invalid Date (review of #797).
export function personaWeek(date) {
  if (date != null && !/^\d{4}-\d{2}-\d{2}$/.test(date)) return null;
  const at = new Date(`${date ?? DEMO_TODAY}T12:00:00Z`);
  if (Number.isNaN(at.getTime())) return null;
  const monday = new Date(at);
  monday.setUTCDate(at.getUTCDate() - ((at.getUTCDay() + 6) % 7));
  const days = [];
  for (let i = 0; i < 7; i += 1) {
    const d = new Date(monday);
    d.setUTCDate(monday.getUTCDate() + i);
    const iso = d.toISOString().slice(0, 10);
    const when = iso < DEMO_TODAY ? 'past' : iso === DEMO_TODAY ? 'today' : 'ahead';
    days.push(demoDay(iso, when, i >= 5));
  }
  return {
    today: DEMO_TODAY,
    place: { query: 'Springfield, Illinois', label: 'Springfield, Illinois, US' },
    weather_error: null,
    life: {
      household: [{ person: 'Theo', relation: 'partner' }],
      alone: false,
      sleep: { bed: '23:00', wake: '07:00' },
      never: ['caring'],
      error: null,
      draft: null,
      undraftable: null,
    },
    routine: {
      digest: '0'.repeat(64),
      cell: 'full_time',
      // A drafted week waiting on the owner, so the demo shows the review.
      draft: {
        text: '# Drafted by a model from what you wrote of them.\n\n[[anchor]]\nwhat = "field survey"\nactivity = "work"\ndays = ["tue", "thu"]\nat = "08:00"\nminutes = 360\nchance = 1.0\n\n[[anchor]]\nwhat = "harbour swim"\nactivity = "exercise"\ndays = ["sat"]\nat = "07:00"\nminutes = 60\nchance = 0.7\nmonths = ["may", "jun", "jul", "aug", "sep"]\n',
        digest: '1'.repeat(64),
        anchors: [
          { what: 'field survey', activity: 'work', days: [1, 3], start_minute: 480, minutes: 360, chance: 1 },
          { what: 'harbour swim', activity: 'exercise', days: [5], start_minute: 420, minutes: 60, chance: 0.7, months: [5, 6, 7, 8, 9] },
        ],
        error: null,
        kept_cell: 'full_time',
        edited: false,
      },
      undraftable: null,
      notes: '- survey days are Tuesdays and Thursdays\n- swims in the harbour through the warm months\n',
    },
    week: { monday: monday.toISOString().slice(0, 10), days, folded: null, unavailable: null },
    // Her story over the week (`story::to_json`): invented events.
    story: days.map((d, i) => ({
      date: d.date,
      weather: i % 3 === 0 ? { sky: 'rain', high_c: 9, low_c: 4 } : { sky: 'cloudy', high_c: 12, low_c: 6 },
      morning: { energy: 'normal', stress: 'normal', mood: 'normal' },
      evening: { energy: i === 2 ? 'low' : 'normal', stress: i === 2 ? 'high' : 'normal', mood: 'normal' },
      events: i === 2
        ? [{ storylet: 'deadline_crunch', title: 'a deadline crunch', size: 'minor', people: [], effect: { energy: 0, stress: 1, mood: 0 }, importance: 1.33, shown: 'a deadline crunch' }]
        : i === 4
          ? [{ storylet: 'good_news_friend', title: '{who} shared big good news', size: 'major', people: [DEMO_P(1)], effect: { energy: 0, stress: 0, mood: 1 }, importance: 5.6, shown: 'Ines shared big good news' }]
          : [],
      kept: d.when !== 'ahead',
    })),
  };
}

// Her network on the People tab, an invented cast (the shapes
// `PersonaChats::people` serves).
const demoEvent = (id, person, other, event, extra = {}) => ({
  id: id.repeat(32).slice(0, 32),
  person,
  other,
  event,
  tie: null,
  label: null,
  layer: null,
  when: { on: null, precision: 'unknown', said: null },
  context: null,
  source: 'owner',
  recorded_at: '2026-10-30T12:00:00.000Z',
  ...extra,
});
const demoEdge = (extra) => ({ tie: null, label: null, layer: null, valence: null, status: 'active', started: null, ended: null, last: null, unreadable: 0, unclean: false, ...extra });
const DEMO_P = (n) => String(n).repeat(32).slice(0, 32);
export const personaPeople = {
  people: [
    {
      id: DEMO_P(1), name: 'Ines', aliases: ['Nessa'], role: 'older sister', description: 'Runs a bakery two towns over.',
      character: null, portrait: null, source: 'owner', known_to_owner: true,
      edge: demoEdge({ tie: 'kin', label: 'sister', layer: 5, valence: 'warm', started: { on: '1994-01-01', precision: 'year', said: '1994' } }),
      events: [demoEvent('a', DEMO_P(1), null, 'formed', { tie: 'kin', label: 'sister', layer: 5, when: { on: '1994-01-01', precision: 'year', said: '1994' } }), demoEvent('b', DEMO_P(1), null, 'strengthened', { when: { on: '2025-06-01', precision: 'season', said: 'summer 2025' }, context: 'helped her move' })],
    },
    {
      id: DEMO_P(2), name: 'Theo', aliases: [], role: 'lab partner', description: null,
      character: null, portrait: null, source: 'owner', known_to_owner: true,
      edge: demoEdge({ tie: 'colleague', layer: 15, valence: 'tense', started: { on: '2023-09-01', precision: 'season', said: 'autumn 2023' } }),
      events: [demoEvent('c', DEMO_P(2), null, 'formed', { tie: 'colleague', layer: 15, when: { on: '2023-09-01', precision: 'season', said: 'autumn 2023' } }), demoEvent('d', DEMO_P(2), null, 'conflict', { when: { on: '2026-03-01', precision: 'month', said: 'March 2026' }, context: 'over the grant' })],
    },
    {
      id: DEMO_P(3), name: 'Rory', aliases: [], role: 'ex', description: null,
      character: null, portrait: null, source: 'owner', known_to_owner: true,
      edge: demoEdge({ tie: 'ex', layer: 50, status: 'ended', ended: { on: '2022-01-01', precision: 'year', said: '2022' } }),
      events: [demoEvent('e', DEMO_P(3), null, 'ended', { tie: 'ex', when: { on: '2022-01-01', precision: 'year', said: '2022' } })],
    },
  ],
  ties: [
    { a: DEMO_P(1), b: DEMO_P(2), edge: demoEdge({ tie: 'acquaintance' }), events: [demoEvent('f', DEMO_P(1), DEMO_P(2), 'met', { tie: 'acquaintance' })] },
  ],
  problems: [],
  overlap: [{ line: 6, text: 'Her older sister Ines runs a bakery two towns over.' }],
  // A proposal from identity.md waiting on the owner.
  proposal: {
    people: [
      { name: 'Pell', aliases: [], role: 'diving buddy', description: 'Checks her gear before every dive.', tie: 'friend', label: null, layer: 15 },
      { name: 'Ines', aliases: ['Nessa'], role: 'older sister', description: null, tie: 'kin', label: 'sister', layer: 5 },
    ],
    stale: false,
  },
  characters: [],
};

// The demo's time slider: the fixture's events up to a day, and the people
// any of them are about, folded no further than the page needs (each edge's
// valence and status from its last event by then).
export function personaPeopleAsOf(asOf) {
  if (!asOf || !/^\d{4}-\d{2}-\d{2}$/.test(asOf)) return personaPeople;
  const by = (e) => (e.when?.on ?? '0000-01-01') <= asOf;
  const mood = { conflict: 'tense', strengthened: 'warm', reconciled: 'warm', renewed: 'warm' };
  // As `Network::as_of` keeps them: someone with an event by then, or with
  // no event at all, who has been there from the beginning (review of #804).
  const people = personaPeople.people
    .filter((p) => !p.events.length || p.events.some(by))
    .map((p) => ({ ...p, events: p.events.filter(by) }))
    .map((p) => {
      if (!p.events.length) return p;
      const last = p.events[p.events.length - 1];
      return { ...p, edge: { ...p.edge, valence: p.events.map((e) => mood[e.event]).filter(Boolean).pop() ?? null, status: last.event === 'ended' ? 'ended' : 'active' } };
    });
  const ids = new Set(people.map((p) => p.id));
  const ties = personaPeople.ties.filter((t) => ids.has(t.a) && ids.has(t.b));
  return { ...personaPeople, people, ties, as_of: asOf };
}

export const personaFiles = {
  identity: {
    file: 'identity.md',
    digest: '0'.repeat(64),
    text: "# Mara\n\n<!-- Who Mara is, in your words. -->\n\n## Core\nA marine ecologist who distrusts easy answers.\n\n## How she talks\nDry and precise, with a running joke about kelp.\n",
    // The shapes `mdform::split` and `persona::settings_form` serve.
    form: {
      doc: {
        title: 'Mara',
        note: 'Who Mara is, in your words.',
        body: '',
        sections: [
          { heading: 'Core', note: '', body: 'A marine ecologist who distrusts easy answers.' },
          { heading: 'How she talks', note: '', body: 'Dry and precise, with a running joke about kelp.' },
        ],
      },
      fixed: ['Core'],
    },
  },
  motivation: {
    file: 'motivation.md',
    digest: '1'.repeat(64),
    text: "# What Mara wants\n\nThe kelp model published before the grant renewal.\n",
    form: { doc: { title: 'What Mara wants', note: '', body: 'The kelp model published before the grant renewal.', sections: [] }, fixed: [] },
  },
  settings: { file: 'persona.toml', digest: '2'.repeat(64), text: 'display      = "Mara"\nrelationship = "colleague"\ncharacter    = "maya"\nvoice        = "reading-voice"\ngroups       = ["kelp"]\n\n[tools]\nallow = ["web_search"]\n\n[safety]\ndisclosure = true\ncrisis     = true\n',
    form: {
      form: {"sections": [{"title": "Who they are", "fields": [{"path": "display", "label": "Name", "help": "How the persona is shown and addressed.", "kind": "text", "max": 80, "optional": true, "placeholder": "the folder name"}, {"path": "relationship", "label": "Relationship", "help": "Templates that shape how it relates to you.", "kind": "chips", "options": [{"value": "character", "label": "character"}, {"value": "coach", "label": "coach"}, {"value": "collaborator", "label": "collaborator"}, {"value": "colleague", "label": "colleague"}, {"value": "devils_advocate", "label": "devils_advocate"}, {"value": "friend", "label": "friend"}, {"value": "reflective", "label": "reflective"}, {"value": "romantic", "label": "romantic"}, {"value": "simulated", "label": "simulated"}, {"value": "teacher", "label": "teacher"}], "free": false}, {"path": "groups", "label": "Groups", "help": "Groups share what you tell them with every member.", "kind": "chips", "options": [{"value": "kelp", "label": "kelp"}], "free": false}, {"path": "character", "label": "Portrait", "kind": "choice", "options": [{"value": "maya", "label": "maya"}, {"value": "john", "label": "john"}], "none": "No portrait"}, {"path": "voice", "label": "Voice", "help": "How it sounds on a call. Each one plays in Library → Voices.", "kind": "choice", "options": [{"value": "default", "label": "default"}, {"value": "reading-voice", "label": "reading-voice"}], "none": "Default voice"}]}, {"title": "Model and tools", "fields": [{"path": "model", "label": "Model", "help": "Not built yet: saved now; chats use the model picked in the chat.", "unbuilt": true, "kind": "text", "max": 128, "optional": true, "placeholder": "the model the chip picks"}, {"path": "tools.allow", "label": "Tools", "help": "A tool a persona may never have, or one that could send somewhere the model names, is refused when a chat starts.", "kind": "chips", "options": [], "free": true}, {"path": "files.answers", "label": "Answers from", "kind": "choice", "options": [{"value": "open", "label": "Files and tools"}, {"value": "files", "label": "Files only", "help": "Tools that read the web are withheld."}]}]}, {"title": "Safety", "help": "On by default. Turning one off affects this persona only.", "fields": [{"path": "safety.disclosure", "label": "Disclosure", "help": "The persona is told the chat is marked as an AI, so it need not say so.", "kind": "toggle"}, {"path": "safety.crisis", "label": "Crisis check", "help": "A message that suggests risk of self-harm pauses the persona and shows crisis resources.", "kind": "toggle"}, {"path": "safety.reanchor", "label": "Re-anchor", "help": "Every few turns, and after a gap, it is reminded who it is.", "kind": "toggle"}, {"path": "safety.dose", "label": "Time spent", "help": "Counts turns per day and late at night, shown on the persona.", "kind": "toggle"}]}, {"title": "Memory", "help": "Remembered from its chats each night, and brought into the next chat.", "fields": [{"path": "memory.episodic", "label": "Past conversations", "kind": "toggle"}, {"path": "memory.semantic", "label": "Facts it learns", "kind": "toggle"}, {"path": "memory.user_facts", "label": "Facts about you", "kind": "choice", "options": [{"value": "shared", "label": "Shared"}, {"value": "own", "label": "Its own"}, {"value": "off", "label": "None"}]}, {"path": "memory.about_me", "label": "About-me notes", "kind": "toggle"}, {"path": "memory.self_update", "label": "Self-update", "help": "Not built yet: saved now, used once it is. Sections of its identity evolve; never Core or a fixed one.", "unbuilt": true, "kind": "toggle"}, {"path": "memory.fixed", "label": "Fixed sections", "help": "Not built yet: saved now, used once it is.", "unbuilt": true, "kind": "chips", "options": [], "free": true}]}]},
      values: {"display": "Mara", "relationship": ["colleague"], "groups": ["kelp"], "character": "maya", "voice": "reading-voice", "model": null, "tools.allow": ["web_search"], "files.answers": "open", "safety.disclosure": true, "safety.crisis": true, "safety.reanchor": true, "safety.dose": true, "memory.episodic": true, "memory.semantic": true, "memory.user_facts": "shared", "memory.about_me": true, "memory.self_update": false, "memory.fixed": []},
    },
  },
};

// --- the GitHub picker -----------------------------------------------------

// `/api/github/picker`: Settings → GitHub, shaped as `github::picker::view`
// serialises it. A made-up lab and one other owner; one fork, one archived,
// one repository whose next collect differs from its last, and a mapping in
// each of its states.
const ghPackages = (pypi, npm = { state: 'none_found' }, conda = { state: 'none_found' }) =>
  [
    ['pypi', pypi],
    ['npm', npm],
    ['conda', conda],
  ].map(([registry, p]) => ({ registry, name: null, detected: null, manifest: null, ...p }));
const ghRepo = (owner, name, extra = {}) => ({
  full_name: `${owner}/${name}`,
  name,
  fork: false,
  archived: false,
  private: false,
  pushed_at: '2031-04-12T09:30:00Z',
  listed: true,
  collected: true,
  included: true,
  by_owner: true,
  line: null,
  packages: ghPackages({ state: 'none_found' }),
  ...extra,
});
export const githubPicker = {
  selection: { path: '~/.mecha/github/repos.toml', state: 'read', digest: 'demo-selection' },
  packages: { path: '~/.mecha/github/packages.toml', state: 'read', digest: 'demo-packages' },
  store: {
    state: 'read',
    path: '~/.mecha/github/github.db',
    listed_at: '2031-04-20T10:40:12.004Z',
    last_collect: { started: '2031-04-20T10:40:12.004Z', finished: '2031-04-20T10:44:51.330Z' },
  },
  owners: [
    {
      login: 'example-lab',
      line: { include: 'all', forks: false, archived: false },
      repos: [
        ghRepo('example-lab', 'tool-a', {
          packages: ghPackages(
            { state: 'detected', name: 'tool-a', detected: 'tool-a', manifest: 'pyproject.toml' },
            { state: 'owner_none', detected: 'tool-a-web', manifest: 'package.json' },
          ),
        }),
        ghRepo('example-lab', 'tool-b', {
          packages: ghPackages({ state: 'owner', name: 'tool-b-py', detected: 'toolb', manifest: 'setup.cfg' }),
        }),
        ghRepo('example-lab', 'course-notes', { included: false, line: false, collected: true }),
        ghRepo('example-lab', 'fork-of-upstream', { fork: true, included: false, by_owner: false, collected: false }),
        ghRepo('example-lab', 'old-site', {
          archived: true,
          included: false,
          by_owner: false,
          collected: false,
          pushed_at: '2027-02-01T00:00:00Z',
          packages: ghPackages({ state: 'not_scanned' }, { state: 'not_scanned' }, { state: 'not_scanned' }),
        }),
      ],
      unseen: [],
    },
    {
      login: 'example-collab',
      line: null,
      repos: [
        ghRepo('example-collab', 'shared-data', {
          included: true,
          by_owner: false,
          line: true,
          collected: false,
          private: true,
          packages: ghPackages({ state: 'not_scanned' }, { state: 'not_scanned' }, { state: 'not_scanned' }),
        }),
        ghRepo('example-collab', 'website', { included: false, by_owner: false, collected: false }),
      ],
      unseen: [],
    },
  ],
  registries: ['pypi', 'npm', 'conda'],
  schedule: 'daily at 06:40 America/New_York',
};

// --- features ------------------------------------------------------------

// `/api/features`: the registry's rows, shaped as `feature::all` serialises
// them (the state flattened in, `shown` and `next` beside it, `pending` from
// serve). A full install — everything on but messaging — so the tour shows
// every tab, and Settings → Features shows what an off row looks like.
const on = (id, label, detail, extra = {}) => ({
  id,
  label,
  part_of: null,
  requires: [],
  state: 'on',
  detail,
  switch: extra.part_of ? null : 'on',
  in_use: false,
  shown: true,
  next: null,
  pending: false,
  ...extra,
});
export const features = {
  features: [
    on('web', 'The web app', 'serving the page you are looking at'),
    on('incognito', 'Incognito chat', 'provider `local`', { part_of: 'web' }),
    on('slack', 'Slack remote control', 'tokens stored'),
    on('mail', 'Mail and calendar', '[[mcp]] `mail`, 2 account(s)'),
    on('mail_rules', 'Automatic mail rules', '2 rules', { part_of: null, requires: ['mail'] }),
    on('docs', 'Google Docs, Sheets and Slides', '[[mcp]] `docs`, 1 account(s)'),
    on('graph', 'Knowledge graph', '[[mcp]] `graph`'),
    on('tasks', 'Task board', "rides the graph's kg_task_* tools", { part_of: 'graph' }),
    on('search', 'Web search', 'searxng'),
    on('documents', 'PDF extraction', '[documents]'),
    on('ocr', 'OCR', 'http://127.0.0.1:8085/', { part_of: 'documents' }),
    on('layout', 'Page layout', 'region by region', { part_of: 'ocr' }),
    on('image', 'Image generation', 'http://127.0.0.1:8188/'),
    on('library', 'Character and style library', '~/.mecha/imagelib', { part_of: 'image' }),
    on('personas', 'Personas', '~/.mecha/personas'),
    on('voice', 'Voice', '`mecha voice-serve`, and the facade `mecha serve` mounts on [voice] voice_port 8990'),
    on('dictate', 'Dictation', 'speech to text at http://127.0.0.1:8992/v1', { part_of: 'voice', requires: ['web'] }),
    on('calls', 'Voice calls', "offers to http://127.0.0.1:7860/api/offer", { part_of: 'voice', requires: ['web'] }),
    on('cloning', 'Voice cloning', '~/voices', { part_of: 'voice', requires: ['web'] }),
    on('frontdoor', 'Front door (inbound requests)', '`factory-publish` on PATH'),
    on('publishing', 'Publishing tools', '[[mcp]] `factory`', { part_of: 'frontdoor' }),
    on('github', 'GitHub board (CI, new issues and use, collected through `gh`)', '`mecha github collect` into ~/.mecha/github/github.db'),
    {
      ...on('messages', 'Messages between sessions', null),
      state: 'off',
      detail: undefined,
      reason: 'not enabled in [features]',
      fix: 'mecha features enable messages',
      switch: 'absent',
      shown: false,
      next: 'mecha features enable messages',
    },
    // Off, and said: the demo draws no picture, and a row left out reads as
    // shown to `isShown`, so the picture cards would offer thumbs that the
    // demo's routes then refuse.
    {
      ...on('image_learning', 'Image learning (your verdicts on pictures, kept to make later ones better)', null, { requires: ['image'] }),
      state: 'off',
      detail: undefined,
      reason: 'not enabled in [features]',
      fix: 'mecha features enable image_learning',
      switch: 'absent',
      shown: false,
      next: 'mecha features enable image_learning',
    },
  ],
  unknown_switches: [],
};

// `/api/hud…`: one installed dashboard, made up, shaped as `serve/hud.rs`
// serves it — the board list (`BoardStatus`), the checked spec, and each
// dataset as the store writes it (`columns` + `rows`).
const HUD_AT = '2031-04-20T18:05:00Z';
const hudSites = ['North', 'South', 'Annex'];
const hudVisits = [];
for (let d = 0; d < 7; d++) {
  hudSites.forEach((site, i) => {
    hudVisits.push([`2031-04-${String(14 + d).padStart(2, '0')}`, site, ((d * 7 + i * 5) % 23) + 4]);
  });
}
export const hudBoards = {
  proposals: [],
  boards: [
    {
      id: 'lab_week',
      title: 'Lab week',
      refusals: [],
      unreadable_ledger_lines: 0,
      loaders: [
        { name: 'visits_by_day', source: 'lab', last: null, generated_at: HUD_AT, stale: false, dataset_error: null },
        { name: 'instruments', source: 'lab', last: null, generated_at: HUD_AT, stale: false, dataset_error: null },
      ],
    },
  ],
};
export const hudBoard = {
  id: 'lab_week',
  spec: {
    version: 1,
    title: 'Lab week',
    theme: 'default',
    datasets: ['visits_by_day', 'instruments'],
    filters: [{ id: 'site', label: 'Site', dataset: 'visits_by_day', field: 'site' }],
    panels: [
      { type: 'kpi', title: 'Visits this week', dataset: 'visits_by_day', value: { op: 'sum', field: 'visits' } },
      { type: 'kpi', title: 'Busiest day', dataset: 'visits_by_day', value: { op: 'max', field: 'visits' } },
      { type: 'kpi', title: 'Instruments', dataset: 'instruments', value: { op: 'count' } },
      { type: 'kpi', title: 'Instrument hours', dataset: 'instruments', value: { op: 'sum', field: 'hours' } },
      {
        type: 'chart',
        title: 'Visits per day',
        span: 2,
        vegalite: {
          data: { name: 'visits_by_day' },
          mark: 'bar',
          encoding: {
            x: { field: 'day', type: 'temporal', timeUnit: 'yearmonthdate', title: null },
            y: { field: 'visits', type: 'quantitative', aggregate: 'sum', title: 'visits' },
            color: { field: 'site', type: 'nominal', title: null },
          },
        },
      },
      { type: 'table', title: 'Instrument hours', span: 2, dataset: 'instruments', columns: ['instrument', 'hours'] },
      { type: 'text', span: 4, markdown: 'Pilot sessions are **excluded**.' },
    ],
  },
};
export const hudData = {
  visits_by_day: {
    name: 'visits_by_day',
    generated_at: HUD_AT,
    generation: 3,
    loader_digest: 'demo',
    columns: [
      { name: 'day', type: 'date' },
      { name: 'site', type: 'string' },
      { name: 'visits', type: 'integer' },
    ],
    rows: hudVisits,
    external: false,
  },
  instruments: {
    name: 'instruments',
    generated_at: HUD_AT,
    generation: 3,
    loader_digest: 'demo',
    columns: [
      { name: 'instrument', type: 'string' },
      { name: 'hours', type: 'float' },
    ],
    rows: [
      ['Scanner A', 31.5],
      ['Scanner B', 12.25],
      ['Eye tracker', 7.0],
    ],
    external: false,
  },
};

// Settings → LoRAs. Made-up entries and files: mecha ships and names no LoRA.
const loraBase = {
  locked: false,
  source: 'shared',
  path: '/home/demo/.mecha/loras.toml',
  new_path: '/home/demo/.mecha/loras.toml',
  ignored: null,
  unreadable: null,
  skipped: [],
  unused_error: null,
};
export const lorasImage = {
  ...loraBase,
  family: 'qwen-image',
  dir_key: '[image] loras_dir',
  folders: ['/home/demo/ComfyUI/models/loras'],
  entries: [
    { name: 'watercolor', about: 'loose watercolor washes', file: 'styles/watercolor_qi.safetensors', frames: null, references: null, strength: 0.7, trigger: 'watercolor painting', always: false, status: 'checked', reason: null },
    { name: 'inkline', about: 'fine ink outlines', file: 'inkline.safetensors', frames: null, references: null, strength: 1, trigger: null, always: false, status: 'mismatch', reason: 'left out: it says `model = "qwen-image"`, and "inkline.safetensors" is made for h3' },
  ],
  unused: [{ file: 'styles/pastel_qi.safetensors', family: 'qwen-image', note: null }],
};
// A picture layer's list, as `/api/loras/image/layer/*` answers it.
const loraChoices = lorasImage.entries.map((e) => ({ name: e.name, about: e.about, status: e.status, reason: e.reason }));
export const loraLayerChat = { locked: false, layer: 'set', names: ['watercolor'], chat: ['watercolor'], chat_damaged: false, max: 3, choices: loraChoices };
export const loraLayerPersona = { ...loraLayerChat, layer: 'inherit', names: [] };
export const lorasVideo = {
  ...loraBase,
  family: 'h3',
  dir_key: '[video] loras_dir',
  folders: ['/home/demo/ComfyUI-video/models/loras'],
  entries: [
    { name: 'wave', about: 'a friendly wave', file: null, frames: 'wave_fl.safetensors', references: 'wave_ref.safetensors', strength: 0.8, trigger: 'waving hello', always: false, status: 'checked', reason: null },
    { name: 'grain', about: 'film grain', file: null, frames: 'grain.safetensors', references: 'grain.safetensors', strength: 0.5, trigger: null, always: true, status: 'checked', reason: null },
  ],
  unused: [
    { file: 'spin_ref.safetensors', family: 'h3', note: null },
    { file: 'styles/watercolor_qi.safetensors', family: 'qwen-image', note: null },
  ],
};

// --- mail rules (#mail/rules) --------------------------------------------
//
// The shapes `mecha mail rule list|show|ledger --json` print
// (`mail_rules::RuleView`, `presentation::ledger_views`), read off P3-1's
// structs. Two rules over the cast's own mail: Fairhaven's IT notices are
// archived on their own, and the library's hold notices are tagged in shadow.
const ruleStats = (matched, automatic, undoRate, shadow = false) => [
  {
    verdict_input: 'not_applicable',
    matched_actions: matched,
    matching_threads: matched,
    automatic_mailbox_actions: automatic,
    owner_undos: undoRate ? 1 : 0,
    owner_wrong_matches: 0,
    owner_corrected_actions: undoRate ? 1 : 0,
    undo_rate: automatic ? undoRate : null,
    wrong_match_rate: matched ? 0 : null,
    correction_rate: matched ? undoRate : null,
    // The store sets this on a shadow group: its rates are an upper bound.
    shadow_upper_bound: shadow,
  },
];
const itToml =
  'description = "Fairhaven IT notices"\npriority = 20\n\n[match]\nfrom = ["it-notices@fairhaven.example.edu"]\n\n[[action]]\ndo = "archive"\n';
const holdsToml =
  'description = "Library hold notices"\n\n[match]\nfrom_domain = ["fairhaven-library.example.org"]\n\n[[action]]\ndo = "tag"\ntag = "library"\n';
const itDigest = { directory: 'demo-it-notices' };
const holdsDigest = { directory: 'demo-library-holds' };
const itRule = {
  name: 'it-notices',
  description: 'Fairhaven IT notices',
  approval_digest: itDigest,
  holds: [],
  last_activity: '2026-03-12T14:05:00Z',
  load_error: null,
  fires_7d: 6,
  last_fired: '2026-03-12T14:05:00Z',
  failures: 0,
  groups: [
    {
      group: 'mailbox',
      recorded_mode: 'auto',
      effective_mode: 'auto',
      activated_at: '2026-03-02T09:00:00Z',
      holds: [],
      match_digest: { matcher: 'demo-it' },
      statistics: ruleStats(14, 12, 1 / 12),
    },
  ],
};
const holdsRule = {
  name: 'library-holds',
  description: 'Library hold notices',
  approval_digest: holdsDigest,
  holds: [],
  last_activity: null,
  load_error: null,
  fires_7d: 0,
  last_fired: null,
  failures: 0,
  groups: [
    {
      group: 'private_record',
      recorded_mode: 'shadow',
      effective_mode: 'shadow',
      activated_at: null,
      holds: [],
      match_digest: { matcher: 'demo-holds' },
      statistics: ruleStats(2, 0, null, true),
    },
  ],
};
export const mailRules = [itRule, holdsRule];
export const mailRule = {
  'it-notices': { ...itRule, rule_toml: itToml, inputs: { digest: itDigest, files: { 'rule/rule.toml': itToml } } },
  'library-holds': { ...holdsRule, rule_toml: holdsToml, inputs: { digest: holdsDigest, files: { 'rule/rule.toml': holdsToml } } },
};
const ledgerRow = (id, rule, at, subject, outcome, extra = {}) => ({
  id,
  rule,
  account: 'work',
  thread_id: `thr-${id}`,
  provider_message_id: `msg-${id}`,
  sender: rule === 'it-notices' ? 'it-notices@fairhaven.example.edu' : 'holds@fairhaven-library.example.org',
  subject,
  action: { verb: rule === 'it-notices' ? 'archive' : 'tag', digest: 'demo' },
  group: rule === 'it-notices' ? 'mailbox' : 'private_record',
  mode: rule === 'it-notices' ? 'auto' : 'shadow',
  match_digest: { matcher: rule === 'it-notices' ? 'demo-it' : 'demo-holds' },
  verdict_input: 'not_applicable',
  outcome,
  closes: outcome !== 'would_have',
  matched_because: JSON.stringify(
    rule === 'it-notices' ? { from: ['it-notices@fairhaven.example.edu'] } : { from_domain: ['fairhaven-library.example.org'] },
  ),
  reason: '',
  at,
  headers_partial: false,
  undoable: outcome === 'done',
  wrong_match_allowed: outcome === 'done' || outcome === 'would_have',
  ...extra,
});
// Each ledger row's thread, so the read-only sheet shows the message the row
// is about rather than the demo's fallback thread.
const ruleThread = (id, sender, subject, body) => {
  mailRead[`thr-${id}`] = { subject, meta: `${sender} · work · 2026-03-12 09:00`, body };
};
ruleThread('r7101', 'Fairhaven IT <it-notices@fairhaven.example.edu>', 'Scheduled maintenance: VPN, Saturday 06:00',
  'The campus VPN will be unavailable on Saturday from 06:00 to 08:00 while we apply updates.\n\nNo action is needed.');
ruleThread('r7100', 'Fairhaven IT <it-notices@fairhaven.example.edu>', 'Password expiry reminder',
  'Your campus password expires in 14 days. You can change it at any time from the account portal.');
ruleThread('r7099', 'Fairhaven IT <it-notices@fairhaven.example.edu>', 'Printer queue migration complete',
  'All department printers now use the new print queue. Saved printers will update on their own.');
ruleThread('r7098', 'Fairhaven Library <holds@fairhaven-library.example.org>', 'Your hold is ready: Memory and the Brain',
  'Your hold is ready for pickup at the main desk and will be kept for seven days.');
export const mailRulesLedger = {
  'it-notices': [
    ledgerRow('r7101', 'it-notices', '2026-03-12T14:05:00Z', 'Scheduled maintenance: VPN, Saturday 06:00', 'done'),
    ledgerRow('r7100', 'it-notices', '2026-03-11T09:40:00Z', 'Password expiry reminder', 'done'),
    ledgerRow('r7099', 'it-notices', '2026-03-10T16:12:00Z', 'Printer queue migration complete', 'undone', { undoable: false, wrong_match_allowed: false }),
  ],
  'library-holds': [
    ledgerRow('r7098', 'library-holds', '2026-03-11T08:00:00Z', 'Your hold is ready: Memory and the Brain', 'would_have'),
  ],
};

// Autopilot → Schedules (`GET /api/jobs`): the morning briefing as it runs, and
// a paused Friday sweep running by hand. Invented content.
export function jobs(now = runTime) {
  const ago = (mins) => new Date(now - mins * 60000).toISOString();
  const ahead = (mins) => new Date(now + mins * 60000).toISOString();
  return {
    default_timezone: 'America/New_York',
    scheduler: true,
    unreadable_runs: 0,
    problems: [],
    jobs: [
      {
        name: 'morning', description: 'inbox and calendar for the day',
        prompt: 'Give me a short morning briefing for today: my calendar, the mail that needs me, and anything overdue on the board.',
        schedule: '0 7 * * *', timezone: 'America/New_York', enabled: true, carry_last_answer: false,
        permission: 'read_only', tools: ['mail__mail_recent', 'mail__calendar_list_events', 'kg_task_list'],
        tool_profile: null, kept: ['timeout 10m', 'works in ~/.mecha/work/morning'], next: ahead(20 * 60), running: null, running_unknown: null,
        last: { status: 'finished', at: ago(20), manual: false, session: 'demo-draft', detail: null },
        version: '1203-1',
      },
      {
        name: 'friday-sweep', description: 'what is overdue or due next week',
        prompt: 'Go through my task board. List anything overdue, then anything due next week, with its date.',
        schedule: '0 15 * * 5', timezone: 'America/New_York', enabled: false, carry_last_answer: false,
        permission: 'read_only', tools: [], tool_profile: null, kept: ['works in ~/.mecha/work/friday-sweep'], next: null, running: { started_at: ago(2), manual: true, session: 'demo-sweep' }, running_unknown: null,
        last: { status: 'failed', at: ago(850), manual: false, session: 'sweep-850' },
        version: '220-2',
      },
    ],
  };
}

/** The next three times a schedule fires, for the demo's form: daily and
 *  weekday shapes only, read in UTC — enough to show the line. */
export function jobPreview(url, now = Date.now()) {
  const schedule = url.searchParams.get('schedule') ?? '';
  const timezone = url.searchParams.get('timezone') || 'America/New_York';
  const f = schedule.trim().split(/\s+/);
  if (f.length !== 5) return { next: [], timezone, error: 'a schedule is five fields: minute hour day month weekday' };
  const next = [1, 2, 3].map((d) => new Date(now + d * 86400000).toISOString());
  return { next, timezone };
}
