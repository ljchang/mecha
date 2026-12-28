import { byMine } from './home-view.js';
import { boardColumns, closed, running, shortDay, waitOf } from './task-view.js';

const FOLDS_KEY = 'mecha.task-folds.v1';

// Only section ids and switches belong on disk. Drafts and names stay in memory.
function switches(value) {
  return Object.fromEntries(Object.entries(value ?? {}).filter(([key, on]) =>
    on === true && /^(p:[a-zA-Z0-9_-]+|quiet|someday|done|archive)$/.test(key)));
}

export function readFolds() {
  try { return switches(JSON.parse(localStorage.getItem(FOLDS_KEY))); }
  catch { return {}; }
}

export function writeFolds(folds) {
  try { localStorage.setItem(FOLDS_KEY, JSON.stringify(switches(folds))); }
  catch { /* Device storage is optional. */ }
}

export function projectName(projects, id) {
  if (!id) return;
  return projects?.find(p => p.status === 'active' && p.node_id === id)?.name;
}

export function projectChoices(projects, find) {
  const part = find.trim().toLowerCase();
  return projects.filter(p => p.status !== 'archived' && p.name.toLowerCase().includes(part));
}

// Recheck against the visible listing, including a pending archive.
export function offeredList(t, projects) {
  if (!t.list_offer || t.shape !== 'list-item' || t.project_id || t.project || t.parked_at || closed(t)) return null;
  return projects?.find(p => p.node_id === t.list_offer && p.status === 'active' && p.layout === 'checklist') ?? null;
}

export function projectChip(t) {
  return t.project_by_mecha && t.project ? 'mecha chose ' + t.project : null;
}

export function taskForm(t = {}) {
  return {
    name: t.name ?? '', lane: t.lane ?? 'yours', due: t.due_at?.slice(0, 10) ?? '',
    project: t.project_id ?? null, notes: t.notes ?? '', context: t.context ?? '',
  };
}

// Never replay the rest of an old form over a newer reading or filing.
export function taskChanges(row, form) {
  const before = taskForm(row);
  return Object.fromEntries(Object.entries(form).filter(([key, value]) =>
    value !== before[key] && !(key === 'lane' && value === null)));
}

export function dropIndex(from, over, after) {
  const boundary = over + Number(after);
  const to = boundary - Number(from < boundary);
  return from < 0 || over < 0 || from === to ? null : to;
}

// One failed read is not a graph without projects. Dropping the list would
// swap the page out, and lose a lane chosen in an open form.
export function heldProjects(last, list, failed) {
  if (!failed) return { projects: list };
  return last
    ? { projects: last, warning: 'Projects could not be refreshed. Showing the last list.' }
    : { projects: null, warning: 'Projects are unavailable. Check that mecha-graph is installed and up to date.' };
}

function quiet(p, now) {
  const stamp = p.last_activity_at || p.listed_at;
  const utc = /^\d{4}-\d\d-\d\d /.test(stamp) ? stamp.replace(' ', 'T') + 'Z' : stamp;
  return p.rank == null && now - Date.parse(utc) >= 30 * 86400000;
}

export const checklist = t => t.project_listed && t.project_layout === 'checklist';

// A link from a run must open the card even when its project was folded.
export function revealTask(t, projects, folds, now = Date.now()) {
  if (t.parked_at) return { ...folds, someday: true };
  if (closed(t) && !(checklist(t) && t.status === 'done')) return { ...folds, done: true };
  const p = t.project_listed && projects.find(p => p.node_id === t.project_id);
  return { ...folds, ...(p && quiet(p, now) ? { quiet: true } : {}), ['p:' + (p?.node_id ?? '_')]: false };
}

// Keep the store's order, even for empty projects. An unlisted parent is
// information about the task, never authority to create a project.
export function sections(projects, items, { folds = {}, whose = 'both', board = false, now = Date.now() }) {
  const byId = new Map(projects.map(p => [p.node_id, p]));
  const groups = [];
  const filed = new Map();
  const parked = [], done = [], cards = [];
  for (const t of items) {
    const p = t.project_listed && byId.get(t.project_id);
    const list = p?.layout === 'checklist';
    const lane = list ? 'yours' : t.lane ?? (running(t) ? 'mecha' : 'yours');
    if ((whose === 'mine' && lane === 'mecha') || (whose === 'mecha' && !['shared', 'mecha'].includes(lane))) continue;
    if (t.parked_at) parked.push(t);
    else if (p?.status !== 'archived') {
      if (board) {
        if (!list) cards.push(t);
      } else if (closed(t) && !(list && t.status === 'done')) done.push(t);
      else {
        const id = p?.node_id;
        if (!filed.has(id)) filed.set(id, []);
        filed.get(id).push(t);
      }
    }
  }
  function section(project) {
    const id = project?.node_id;
    const key = 'p:' + (id ?? '_');
    const all = byMine(filed.get(id) ?? []).sort((a, b) => Number(closed(a)) - Number(closed(b)));
    groups.push({ key, project, label: project?.name ?? 'No project', open: !folds[key],
      count: all.length, rows: folds[key] ? [] : all, filing: true });
  }
  function more(key, label, rows) {
    if (rows.length || key === 'done') groups.push({
      key, label, count: rows.length, open: !!folds[key], more: true,
      rows: folds[key] && (key === 'someday' || key === 'done') ? rows : [],
    });
  }
  const archived = projects.filter(p => p.status === 'archived');
  if (board) {
    // A hand order counts within one project, so it cannot order a status.
    for (const c of boardColumns(cards, 'due')) {
      groups.push({ ...c, key: c.status, open: true, count: c.total });
    }
  } else {
    const active = projects.filter(p => p.status !== 'archived');
    const older = active.filter(p => quiet(p, now));
    active.filter(p => !quiet(p, now)).forEach(section);
    section(null);
    more('quiet', 'Quieter projects', older);
    if (folds.quiet) older.forEach(section);
  }
  more('someday', 'Someday', parked);
  if (!board) {
    more('done', 'Done', done);
    more('archive', 'Archived projects', archived);
  }
  return groups;
}

export function dateChoice(days, today = new Date()) {
  if (days === null) return '';
  const date = new Date(today);
  date.setDate(date.getDate() + days);
  return [date.getFullYear(), date.getMonth() + 1, date.getDate()].map(n => String(n).padStart(2, '0')).join('-');
}

// Project moves stay local during the undo interval. Closing or reloading
// the page flushes the same command as the timer.
export function pendingRows(items, hold, projects) {
  if (!hold) return items;
  if (hold.moves) {
    const ranks = new Map(hold.moves.map(m => [m.task, m.position]));
    return items.map(t => ranks.has(t.id) ? { ...t, position: ranks.get(t.id) } : t);
  }
  if (hold.tick) return items.map(t => t.id === hold.id ? { ...t, status: hold.status } : t);
  if (hold.path === 'bring-back') return items.map(t => t.id === hold.id ? { ...t, parked_at: null } : t);
  if (hold.path !== 'project') return items.filter(t => t.id !== hold.id);
  const parent = projects.find(p => p.node_id === hold.body.project);
  return items.map(t => t.id === hold.id ? { ...t, parked_at: hold.bringBack ? null : t.parked_at, project: parent?.name, project_id: parent?.node_id,
    project_listed: !!parent, project_layout: parent?.layout, project_by_mecha: false, list_offer: null } : t);
}

// The keyboard can pan the visual viewport as well as shrink it.
export function fitSheet(node, viewport) {
  if (!viewport) return () => {};
  function fit() {
    node.style.setProperty('--height', viewport.height + 'px');
    node.style.top = viewport.offsetTop + 'px';
    node.style.maxWidth = viewport.width + 'px';
  }
  fit();
  viewport.addEventListener('resize', fit);
  viewport.addEventListener('scroll', fit);
  return () => {
    viewport.removeEventListener('resize', fit);
    viewport.removeEventListener('scroll', fit);
  };
}

export function taskSummary(t, state, due, board) {
  const lane = t.lane === 'mecha' ? 'mecha will do this' : t.lane === 'shared' ? 'You and mecha' : '';
  return [
    t.parked_at ? 'Someday' : state || (closed(t) ? t.status : !checklist(t) && lane),
    t.now && 'Now', due, t.context,
    !projectChip(t) && (board || !t.project_listed || closed(t) || t.parked_at) && t.project,
  ].filter(Boolean).join(' · ');
}

export const refreshProjects = (poll, last, now) => !poll || now - last >= 60_000;

export function foldedState(task, state, questions, plan) {
  if (state === 'needs') return questions?.some(q => q.kind === 'plan') ? 'Plan ready for you' : 'Stopped on your question';
  if (state === 'working' && !plan?.earlier) {
    const at = plan?.items?.findIndex(step => step.status === 'in_progress');
    return 'mecha is working' + (at >= 0 ? `, step ${at + 1} of ${plan.items.length}` : '');
  }
  if (state === 'waiting') {
    const wait = waitOf(task);
    if (wait) return wait.line + (task.wait.since && !wait.line.includes(' since ') ? ' since ' + shortDay(task.wait.since) : '');
  }
  return null;
}
