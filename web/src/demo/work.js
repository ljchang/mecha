// In-memory only. Both readers exercise the real request and form.
import { mail } from './fixtures.js';

const plans = new Map();
let height;
export function example(thread) {
  const paper = thread.thread_id === 'thr-paper';
  const sender = mail.find(m => m.thread_id === thread.thread_id)?.from || 'tavi@example.test';
  return {
    deliverable: 'reply', goes_to: {addresses:[{address:sender}]},
    preview: paper ? {
      text:'Hi Tavi,\n\nHere’s Sora’s Hyper preprint, {{paper}}. You can find the data here: {{data_link}}.\n\nBest,',
      blanks:[{name:'paper',source:{kind:'read',tool:'mail_search'}}, {name:'data_link',source:{kind:'owner'}}],
    } : {text:'Thanks for asking. I’m afraid I can’t take this on right now.',blanks:[]},
    steps:paper ? [{text:'Find the Hyper PDF in the earlier mail.',by:'mecha'}, {text:'Share the data link.',by:'owner'}] : [{text:'Prepare a short reply.',by:'mecha'}],
    people_to_ask:[], done_when:{kind:'reply_sent',id:thread.thread_id},
  };
}

const turns = new Map();
export function work(req, now = Date.now()) {
  const {thread,act}=req;
  const key=JSON.stringify(thread);
  if (act==='height') { height = req.height; return {}; }
  if (!plans.has(key)) {
    const offer = mail.find(m => m.thread_id === thread.thread_id)?.bucket === 'respond';
    plans.set(key, {status:offer?'offered':null,offer:offer?'Work out a reply together?':null, version:0, messages:[],changed:[]});
  }
  const p=plans.get(key);
  if (act==='decline') { p.status='dropped'; p.offer=null; }
  if (['plan','take','revise'].includes(act)) {
    p.offer = null;
    p.notice = null;
    p.options = [];
    if (!p.brief) p.status = 'planning';
    if (act === 'revise') p.messages.push({owner:true,text:req.text});
    turns.set(key, {start:now, text:req.text});
  }
  const turn = turns.get(key);
  if (turn) {
    const run = String(turn.start);
    const elapsed = now - turn.start;
    if (act === 'stop' && req.run === run) {
      p.notice = 'Planning stopped.';
    } else if (elapsed < 3000) {
      const activity = elapsed < 1000 ? 'Reading the thread' : elapsed < 2000 ? 'Looking in your mail' : 'Writing the plan';
      return {...p, height, busy:true, run, activity};
    } else {
      propose(p, thread, turn.text);
      p.version++;
    }
    turns.delete(key);
  }
  if (act==='edit') {
    p.changed=Object.keys(req.brief).filter(k => p.changed.includes(k) || JSON.stringify(req.brief[k])!==JSON.stringify(p.brief[k]));
    p.brief=req.brief;
  }
  if (act==='start') {
    p.status='started';
    p.started=now;
    p.agreed=true;
  }
  if (p.status==='started') {
    const age = now - p.started;
    const people = p.brief.people_to_ask.map(r => r.to.display_name || r.to.address);
    const person = people[0];
    const since = new Date(p.started).toLocaleDateString('en', {weekday:'short'});
    const line = age < 8000 || people.length < 2
      ? 'Waiting for ' + people.join(' and ') + ' since ' + since
      : person + ' answered. Waiting for ' + people.slice(1).join(' and ') + '.';
    const state = age < 4000 ? 'working' : person && age < 12000 ? 'person' : 'draft_ready';
    p.progress = {state, session:'demo-work', line, person, since:new Date(p.started).toISOString()};
  }
  if (!['view','shown'].includes(act)) p.version++;
  return {...p,height};
}

function propose(p, thread, text) {
  const paper = thread.thread_id === 'thr-paper';
  if (!p.brief) {
    p.status = 'proposed';
    p.brief = example(thread);
    if (!paper) p.brief.people_to_ask.push(
      {id:'venue',to:{address:'ana@example.test',display_name:'Ana'},subject:'Room',body:'Can we use the room on Friday?',attachments:[]},
      {id:'time',to:{address:'bo@example.test',display_name:'Bo'},subject:'Time',body:'Can you make it at noon?',attachments:[]},
    );
  }
  if (!text || (paper && !p.changed.length && !/about /i.test(text))) {
    p.options = paper ? ['The one about timing','The one about motion'] : ['Yes, decline','No, accept'];
    p.messages.push({text:paper ? 'I found two Hyper studies. Which one did you mean? Which data link should I use?' : 'I wrote this as a no. Is it?'});
    return;
  }
  p.kept = p.changed.filter(k => ['preview','steps'].includes(k));
  if (paper) {
    if (!p.kept.includes('steps')) p.brief.steps[0].text='Look in the earlier mail for the study you specified.';
    if (!p.kept.includes('preview')) {
      p.brief.preview.text=example(thread).preview.text.replace('Hyper preprint', () => 'Hyper preprint about '+text.split(/about /i).at(-1).trim());
    }
    p.messages.push({text:p.kept.length?'I kept your edits and noted the correction.':'I changed which paper to look for.'});
  } else {
    const accept = text === 'No, accept' && !p.kept.includes('preview');
    if (accept) p.brief.preview.text='Thanks for asking. I’d be glad to.';
    p.messages.push({text:accept ? 'I changed the reply to a yes.' : 'I kept the short reply.'});
  }
}
