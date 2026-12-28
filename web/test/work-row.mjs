import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { compile, compileModule } from 'svelte/compiler';
import { render } from 'svelte/server';
registerHooks({
  load(url, context, next) {
    if (url.endsWith('?url')) return { format: 'module', shortCircuit: true, source: 'export default ""' };
    if (!url.endsWith('.svelte') && !url.endsWith('.svelte.js')) return next(url, context);
    const source = readFileSync(new URL(url), 'utf8');
    const compiler = url.endsWith('.svelte') ? compile : compileModule;
    return { format: 'module', shortCircuit: true, source: compiler(source, { filename: url, generate: 'server' }).js.code };
  },
});
import { work, example } from '../src/demo/work.js';
import { parts, fill, removePerson, changeKind } from '../src/lib/work-brief.js';
import { commentAction, waitOf } from '../src/lib/task-view.js';

const { default: ReplyAfter } = await import('../src/lib/ReplyAfter.svelte');
const { default: Row } = await import('../src/lib/WorkRow.svelte');
const { default: Brief } = await import('../src/lib/WorkBrief.svelte');
const row = {account:'work',thread_id:'thr-paper'};
const draw = (initial, opened, width) => render(Row, {
  props: { row, phone: width < 1200, initial, opened },
}).body;
let now = 0;
const play = (act, rest) => structuredClone(work({thread:row,act,...rest},now));
const request = (act, rest) => {
  const result = play(act,rest);
  if (!result.busy) return result;
  now += 3100;
  return play('view');
};
assert.equal(commentAction(null, [], { planning:true }), 'plan');
const offer = request('view');
const declined = request('decline');
const running = play('plan');
assert.equal(running.activity,'Reading the thread');
now += 1100;
assert.equal(play('view').activity,'Looking in your mail');
now += 1100;
assert.equal(play('view').activity,'Writing the plan');
assert.equal(play('stop',{run:running.run}).notice,'Planning stopped.');
assert.equal(play('view').brief,undefined);
const first = request('plan');
assert.deepEqual(first.options, ['The one about timing','The one about motion']);
const chosen = request('revise', {text:first.options[1]});
assert.equal(chosen.messages.at(-2).text, first.options[1]);
assert.deepEqual(chosen.options, []);
const second = request('revise', {text:'Not that study, the one about sound'});
assert.match(second.brief.preview.text, /about sound/);
const brief = structuredClone(second.brief);
const [paper, data] = brief.preview.blanks;
assert.equal(parts(brief.preview.text, brief.preview.blanks)[1], paper);
fill(brief, paper, 'fake');
assert.match(brief.preview.text, /{{paper}}/);
fill(brief, data, 'https://tavi.example.test/$&');
assert.ok(brief.preview.text.includes('https://tavi.example.test/$&'));
brief.steps.splice(1,1);
request('edit', {brief});
const conflict = request('revise',{text:'Try a different paper'});
assert.deepEqual(conflict.brief, brief);
const agreed = {...conflict,status:'approved',agreed:true};
const activeWork = request('start');
now += 5000;
const ready = request('view');
const other = {account:'work',thread_id:'thr-hall'};
work({thread:other,act:'plan'},now);
now += 4000;
const plan = structuredClone(work({thread:other,act:'view'},now));
work({thread:other,act:'start'},now);
now += 5000;
const waitingFor = structuredClone(work({thread:other,act:'view'},now));
const partial = work({thread:other,act:'view'},now+4000);
for (const width of [390,420,1440]) {
  const rest = state => draw(state,false,width);
  assert.match(rest(offer), /Plan this/);
  assert.match(rest(offer), /Not now/);
  for (const state of [{},declined]) {
    assert.match(rest(state), /Plan this/);
    assert.doesNotMatch(rest(state), /Not now/);
  }
  assert.match(rest(first), /Open plan/);
  assert.match(rest(agreed), /View brief/);
  assert.match(rest(activeWork),/Working/);
  assert.ok(rest({...activeWork,progress:{...activeWork.progress,run:'elm'}}).includes('#autopilot/run/elm'));
  assert.match(rest(ready),/Draft ready/);
  const missing = rest({status:'started',progress:{state:'no_report',session:'elm'}});
  assert.match(missing,/No report was saved/);
  assert.doesNotMatch(missing,/Open report|Plan this/);
  const done = rest({status:'started',progress:{state:'done',session:'elm',report:'task-elm'}});
  assert.match(done,/Open report/);
  assert.match(done,/Plan this/);
  assert.doesNotMatch(rest({status:'started',progress:{state:'done',session:'elm'}}),/Open report/);
  assert.match(rest(waitingFor),/Waiting for Ana and Bo since/);
  assert.match(rest(partial),/Ana answered\. Waiting for Bo\./);
  const card = waitOf({wait:{kind:'reply',state:'waiting',people:partial.progress.line}});
  assert.equal(card.line,partial.progress.line);
  assert.equal(card.when,null);
  assert.match(draw(plan,true,width),/Start sends both requests from work/);
  for (const [state,label] of Object.entries({working:'Working',approve:'approve',tell:'answer',decide:'decide',do:'act',draft_ready:'Draft ready',done:'Done',failed:'Failed',stopped:'Stopped'})) {
    const html=rest({status:'started',progress:{state,session:'oak',draft:state==='draft_ready'?'mint':null}});
    assert.ok(html.includes(label));
    assert.ok(html.includes('#autopilot/session/oak'));
    if (state==='draft_ready') assert.ok(html.includes('#mail/drafts/mint'));
  }
  for (const data of [{status:'dropped',agreed:true},{status:'started',progress:{state:'done',session:'elm'}},{status:'dropped',progress:{state:'stopped',session:'elm'}}]) {
    assert.match(rest(data),/Plan this/);
  }
  assert.doesNotMatch(rest(activeWork),/Plan this/);
  const reminder = rest({status:'started',progress:{state:'approve',session:'oak',draft:'leaf',reminder:true}});
  assert.match(reminder, /#mail\/drafts\/leaf[^>]*>Review reminder</);
  assert.doesNotMatch(reminder, />Send</);
  const recovery = request => rest({status:'started',progress:{state:'failed',session:'elm',request,draft:'pine',address:'bo@example.test',person:'Bo'}});
  assert.match(recovery('retry'),/>Try again</);
  assert.match(recovery('retry'),/>Bo<.*bo@example.test/);
  // A started job whose progress cannot be read says so and offers no drop.
  const unread = rest({status:'started',broken:true,notice:'Cannot read this job\'s progress.'});
  assert.match(unread,/Cannot read this job/);
  assert.doesNotMatch(unread,/Drop plan/);
  assert.match(recovery('uncertain'),/Check Sent/);
  assert.match(recovery('uncertain'),/It was sent/);
  assert.match(recovery('uncertain'),/It wasn.t sent/);
  assert.doesNotMatch(recovery('uncertain'),/>Start</);
  assert.match(recovery('sent'),/Continue/);
  assert.match(rest({...first,broken:true}), /Drop plan/);
  assert.match(render(Brief,{props:{brief:second.brief,filling:data,warned:true}}).body,/Start anyway/);
  for (const activity of ['Reading the thread','Looking in your mail','Writing the plan']) {
    const active = {status:'planning', busy:true, run:'this-turn', activity};
    for (const html of [rest(active),draw(active,true,width)]) {
      assert.ok(html.includes(activity));
      assert.match(html, />Stop</);
    }
    assert.match(draw({...active, stopping:true},true,width),/Stopping…/);
  }
  const stopped = draw({status:'planning',notice:'Planning stopped.'},true,width);
  assert.match(stopped, /Planning stopped/);
  assert.doesNotMatch(stopped, />Stop</);
  const question = draw(first,true,width);
  assert.ok(question.indexOf('Which data link') < question.indexOf('The one about motion'));
  assert.match(question, /<button[^>]*><bdi>The one about timing<\/bdi>/);
  assert.doesNotMatch(draw({...first,busy:true},true,width), /The one about motion/);
  assert.doesNotMatch(draw({...first,options:['<img src=x>']},true,width), /<img/);
  assert.match(question,/Tell mecha what to change/);
  assert.doesNotMatch(question, /data-own-keys/); // no catch-all key zone over the row
  assert.match(question,/>Send</);
  assert.match(draw({status:'planning'},true,width), /No brief yet/);
  const open = draw(second,true,width);
  assert.equal(open.includes('Resize plan'), width === 1440);
  assert.equal(open.includes('phone'), width < 1200);
  assert.match(open, /You send the finished draft/);
  assert.doesNotMatch(open, /Show preview|thr-paper|reply_sent/);
  assert.ok(open.indexOf('Check preview') < open.indexOf('about sound'));
  assert.ok(open.indexOf('about sound') < open.indexOf('Check address'));
  assert.match(open, /your reply on this thread is sent/);
  assert.match(open, /Steps \(2\)/);
  assert.match(open, /Done when/);
  assert.ok(open.indexOf('Done when') < open.indexOf('Talk it through'));
  assert.doesNotMatch(open, /The one about timing|Start work/);
  assert.match(open, /Not that study/);
  assert.match(draw(conflict,true,width), /Kept your edits to preview, steps/);
  const preview = open;
  assert.match(preview, /about sound/);
  assert.match(preview, /paper · .*mecha will look/);
  assert.match(preview, /data link · you/);
  assert.match(preview, /tavi@example.test/);
  assert.match(preview, />Edit</);
  assert.match(preview, />Start</);
  assert.doesNotMatch(preview, />Agree<|>Revise</);
  const final = draw(agreed,true,width);
  assert.doesNotMatch(final, />Edit<|>Agree<|>Fill blank</);
  assert.match(final, />Start</);
  assert.doesNotMatch(final, />Send<|>Agree</);
  const ended = {...agreed, status:'dropped',agreed:true};
  assert.match(rest(ended), /View brief/);
  assert.match(draw(ended,true,width), /Work ended/);
  assert.doesNotMatch(draw(ended,true,width), /Starting the work|>Send<|>Agree<|>Edit</);
  const trigger = render(ReplyAfter, {props:{row:{reply_line:'Find the paper'},desk:width>=1200}}).body;
  assert.equal(trigger.includes('Reply after…'), width<1200);
  console.log('ok - mail work row states at',width);
}
const b = example(row);
b.people_to_ask.push({id:'r1',to:{display_name:'Ryn Vale',address:'ryn@example.test'},subject:'Sample',body:'<img src=x> Which group?',attachments:[]});
b.preview.text += ' {{group}}';
b.preview.blanks.push({name:'group',source:{kind:'outreach',request_id:'r1'}});
const renderBrief = editing => render(Brief,{props:{brief:b, editing}}).body;
const html = renderBrief(false);
for (const word of ['mecha will look','data link · you','Ryn Vale’s answer','Check preview','Check message','ryn@example.test','tavi@example.test']) assert.ok(html.includes(word),word);
assert.equal(html.match(/Check address/g).length,2);
assert.doesNotMatch(html, /<img/);
for (const word of ['Save changes','Remove step','Remove person','Address','Subject','Message','Preview','Filled by']) assert.ok(renderBrief(true).includes(word),word);
removePerson(b,0);
assert.equal(b.preview.blanks.at(-1).source.kind,'owner');
changeKind(b,'report',row.thread_id);
assert.equal(b.goes_to,null);
assert.equal(b.done_when.kind,'report_saved');
for (const [kind, words] of Object.entries({report:'your report is saved',decision:'your decision is recorded',new_message:'your message is sent',reply:'your reply on this thread is sent'})) {
  changeKind(b,kind,row.thread_id);
  assert.ok(b.done_when.id);
  b.done_when.id='internal-id';
  for(const editing of [true,false]) {
    const rendered = renderBrief(editing);
    assert.ok(rendered.includes(words));
    assert.doesNotMatch(rendered,/internal-id|Completion ID/);
  }
}
const desk = readFileSync(new URL('../src/lib/MailDesk.svelte',import.meta.url),'utf8');
assert.match(desk, /class="actions"[^]*?aria-keyshortcuts="w"[^]*?Reply after…/);
assert.match(desk, /case 'w':\s*if \(bulk \|\| !cur\?\.reply_line \|\| cur.reply_owed\) return;\s*replyAfter\?\.open/);
console.log('ok - work brief sources, warnings, edits and approval');
