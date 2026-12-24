import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { compile, compileModule } from 'svelte/compiler';
import { render } from 'svelte/server';
registerHooks({
  load(url, context, next) {
    if (!url.endsWith('.svelte') && !url.endsWith('.svelte.js')) return next(url, context);
    const source = readFileSync(new URL(url), 'utf8');
    const compiler = url.endsWith('.svelte') ? compile : compileModule;
    return { format: 'module', shortCircuit: true, source: compiler(source, { filename: url, generate: 'server' }).js.code };
  },
});
import { work, example } from '../src/demo/work.js';
import { parts, fill, removePerson, changeKind } from '../src/lib/work-brief.js';
import { commentAction } from '../src/lib/task-view.js';

const { default: Row } = await import('../src/lib/WorkRow.svelte');
const { default: Brief } = await import('../src/lib/WorkBrief.svelte');
const row = {account:'work',thread_id:'thr-paper'};
const draw = (initial, opened, width, revealed = false) => render(Row, {
  props: { row, phone: width < 1200, initial, opened, revealed },
}).body;
const request = (act, rest) => structuredClone(work({thread:row,act,...rest}));
assert.equal(commentAction(null, [], { planning:true }), 'plan');
const offer = request('view');
const declined = request('decline');
const first = request('plan');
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
const agreed = request('agree');
for (const width of [390,1440]) {
  const rest = state => draw(state,false,width);
  assert.match(rest(offer), /Plan this/);
  assert.match(rest(offer), /Not now/);
  for (const state of [{},declined]) {
    assert.match(rest(state), /Plan this/);
    assert.doesNotMatch(rest(state), /Not now/);
  }
  assert.match(rest(first), /Open plan/);
  assert.match(rest(agreed), /View brief/);
  assert.match(rest({status:'started'}), /Work in progress/);
  assert.match(draw({status:'planning',busy:true},true,width), /Reading the thread/);
  assert.match(draw({status:'planning'},true,width), /No brief yet/);
  const open = draw(second,true,width);
  assert.equal(open.includes('Resize plan'), width === 1440);
  assert.equal(open.includes('phone'), width === 390);
  assert.match(open, /Nothing has been sent and nothing will be/);
  assert.match(open, /Show preview and addresses/);
  assert.match(open, /Steps \(2\)/);
  assert.match(open, /Done when/);
  assert.ok(open.indexOf('Done when') < open.indexOf('Talk it through'));
  assert.doesNotMatch(open, /tavi@|Agree|Start work/);
  assert.match(open, /Not that study/);
  assert.match(draw(conflict,true,width), /Kept your edits to preview, steps/);
  const preview = draw(second,true,width,true);
  assert.match(preview, /about sound/);
  assert.match(preview, /paper · .*mecha will look/);
  assert.match(preview, /data link · you/);
  assert.match(preview, /tavi@example.test/);
  assert.match(preview, />Edit</);
  assert.match(preview, />Agree</);
  assert.doesNotMatch(preview, />Start<|>Send</);
  const final = draw(agreed,true,width,true);
  assert.doesNotMatch(final, />Edit<|>Agree<|>Fill blank</);
  assert.match(final, /Starting the work comes next/);
  assert.doesNotMatch(final, /Revise|>Start</);
  console.log('ok - mail work row states at',width);
}
const b = example(row);
b.people_to_ask.push({id:'r1',to:{display_name:'Ryn Vale',address:'ryn@example.test'},subject:'Sample',body:'<img src=x> Which group?',attachments:[]});
b.preview.text += ' {{group}}';
b.preview.blanks.push({name:'group',source:{kind:'outreach',request_id:'r1'}});
const renderBrief = editing => render(Brief,{props:{brief:b, editing, revealed:true}}).body;
const html = renderBrief(false);
for (const word of ['mecha will look','data link · you','Ryn Vale’s answer','Check preview','Check message','ryn@example.test','tavi@example.test']) assert.ok(html.includes(word),word);
assert.equal(html.match(/Check address/g).length,2);
assert.doesNotMatch(html, /<img/);
for (const word of ['Save changes','Remove step','Remove person','Address','Subject','Message','Preview','Completion ID','Filled by']) assert.ok(renderBrief(true).includes(word),word);
removePerson(b,0);
assert.equal(b.preview.blanks.at(-1).source.kind,'owner');
changeKind(b,'report',row.thread_id);
assert.equal(b.goes_to,null);
assert.equal(b.done_when.kind,'report_saved');
console.log('ok - work brief sources, warnings, edits and approval');
