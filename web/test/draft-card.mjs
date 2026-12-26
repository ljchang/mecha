// Both mounts have to reach the same review. A test of the model alone
// would still pass if chat went back to drawing its own, shorter card.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { ROUTES } from '../src/demo/index.js';
import { heldEntry, saveRecipientsRequest } from '../src/lib/reply-recipients.js';
import { placeDrafts } from '../src/lib/chat-drafts.js';
import { reviewTask, documentOrigin, fillRequest, draftCard, discardRequest, editRequest, attachRequest, reconcileRequest } from '../src/lib/draft-card.js';

const source = (file) => readFileSync(new URL('../src/lib/' + file, import.meta.url), 'utf8');
let passed = 0;
function check(name, test) {
  test();
  console.log('  ok    ' + name);
  passed++;
}

check('chat and outbox mount one review', () => {
  for (const page of ['Chat.svelte', 'Outbox.svelte']) {
    assert.ok(source(page).includes('<DraftCard'), page);
    assert.ok(!source(page).includes('<ReplyRecipients'), page);
  }
  assert.match(source('Outbox.svelte'), /{#key detail.id}\s*<DraftCard/);
  assert.match(source('Chat.svelte'), /{#each entries .*draft:\$\{entry.id\}/);
});

const reply = {
  id: 'd1', status: 'pending', tool: 'mail__mail_reply', body: 'The plans are attached.',
  args: { thread_id: 't1', message_id: 'm1', body_markdown: 'The plans are attached.', reply_all: true, extra: 7 },
  other: [['thread_id', 't1'], ['message_id', 'm1'], ['reply_all', 'true'], ['extra', '7']],
};
const read = { status: 'ok', to: ['alex@example.edu'], cc: [] };

check('only waiting drafts offer Edit and Discard', () => {
  const verbs = (d) => {
    const { canEdit, canDiscard, send } = draftCard(d, read);
    return [canEdit, canDiscard, !!send];
  };
  assert.deepEqual(verbs(reply), [true, true, true]);
  for (const status of ['sent', 'rejected', 'unknown']) {
    assert.deepEqual(verbs({ ...reply, status }), [false, false, false]);
  }
  assert.deepEqual(verbs({ ...reply, delivery_uncertain: true }), [false, false, false]);
});

check('outside text puts the warning first', () => {
  const markup = source('DraftCard.svelte').split('<section class="pane"')[1];
  assert.match(markup, /<div class="scroll">\s*{#if warning}/);
  assert.ok(markup.indexOf('class="taint"') < markup.indexOf('class="dtop"'));
  assert.ok(draftCard({ ...reply, taint: { untrusted: true, armed: false } }).warning);
  assert.ok(draftCard({ ...reply, taint: { armed: true } }).warning);
  assert.ok(!draftCard({ ...reply, taint: { private: true } }).warning);
});

const recipients = { to: ['lee@example.com'], cc: [], answers: { id: 'm1', from: 'alex@example.edu' } };
const saved = {
  ...reply, args: { ...reply.args, recipients },
  other: [...reply.other, ['recipients', JSON.stringify(recipients)]],
};
check('exact arguments keep every key including recipients', () => {
  const model = draftCard(saved);
  assert.deepEqual(JSON.parse(model.exact), saved.args);
  assert.deepEqual(model.unshown, [['extra', '7']]);
  assert.equal(model.replyAll, false);
  assert.match(source('DraftCard.svelte'), /{#if showArgs}<pre class="argdump">{exact}/);
});

check('Send waits for the displayed list and pins it', () => {
  for (const r of [null, { status: 'loading' }, { status: 'error' }, { ...read, editing: true }]) {
    assert.equal(draftCard(reply, r).send, null);
  }
  const send = draftCard(reply, read).send;
  assert.equal(send.url, '/api/outbox/d1/approve');
  assert.deepEqual(JSON.parse(send.request.body), { recipients: { to: read.to, cc: [] } });
  assert.deepEqual(JSON.parse(draftCard(saved).send.request.body).recipients.to, recipients.to);
  assert.equal(draftCard(saved, { ...read, answerId: 'm2' }).send, null);
});

check('Discard accepts an optional reason', () => {
  assert.deepEqual(discardRequest(reply, '  Already handled  '), {
    url: '/api/outbox/d1/reject',
    request: { method: 'POST', headers: { 'content-type': 'application/json' }, body: '{"reason":"Already handled"}' },
  });
  for (const reason of [undefined, '', '  ']) {
    assert.deepEqual(JSON.parse(discardRequest(reply, reason).request.body), { reason: '' });
  }
  assert.equal(discardRequest({ ...reply, status: 'sent' }, ''), null);
});

check('Edit saves only the body and leaves the reply pin for Send', () => {
  const edit = editRequest(saved, 'New words');
  assert.equal(edit.url, '/api/outbox/d1/edit');
  assert.deepEqual(JSON.parse(edit.request.body), { body: 'New words' });
});

check('uncertain delivery takes evidence and no other write', () => {
  const uncertain = { ...reply, delivery_uncertain: true, error: 'Delivery outcome unknown; inspect the destination before retrying. Timed out.' };
  assert.equal(draftCard(uncertain, read).failWhy, 'Timed out.');
  assert.equal(editRequest(uncertain, 'New words'), null);
  assert.equal(discardRequest(uncertain, 'Already handled'), null);
  assert.equal(attachRequest(uncertain, 'notes.txt'), null);
  const act = reconcileRequest(uncertain, 'not-delivered', '  Checked Sent  ');
  assert.equal(act.url, '/api/outbox/d1/reconcile');
  assert.deepEqual(JSON.parse(act.request.body), { outcome: 'not-delivered', evidence: 'Checked Sent' });
});

// The routes for a file and the card's verbs are built from an id, so
// the docs site's scan for literal fetch paths cannot see them.
function demo(path, request = { method: 'GET' }) {
  const url = new URL(path, 'https://example.com');
  for (const [method, pattern, handler] of ROUTES) {
    const match = pattern.exec(url.pathname);
    if (match && (method === request.method || method === '*')) return handler(url, match.slice(1), request);
  }
  assert.fail(`missing demo route ${path}`);
}

check('the demo backlog counts the same newest-first list, including non-mail', () => {
  const { pending } = demo('/api/outbox');
  assert.equal(demo('/api/summary').queues.find((q) => q.queue === 'outbox drafts').depth, pending.length);
  assert.ok(pending.some((r) => r.tool.includes('calendar_')));
  assert.deepEqual(pending, [...pending].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at)));
});

check('the demo chat and outbox review the same reply', () => {
  const chat = demo('/api/chat/main');
  const row = demo('/api/outbox').pending.find((r) => r.id === 'ob-4417');
  const placed = placeDrafts(chat.entries, chat.drafts);
  const at = placed.findIndex((e) => e.kind === 'draft' && e.id === row.id);
  assert.equal(placed[at - 1]?.name, 'mail__mail_reply');
  assert.deepEqual(demo('/api/chat/incognito-test').drafts, []);
  const path = `/api/outbox/${row.id}`;
  const detail = demo(path);
  const read = heldEntry(demo(path + '/recipients'));
  const model = draftCard(detail, { ...read, status: 'ok' });
  assert.ok(model.readThread.verified && model.answered && model.canAttach && model.send);
  const edit = saveRecipientsRequest({ to: 'lee@example.com', cc: '', answers: read.answerId });
  assert.ok(demo(path + '/recipients', edit).ok);
  assert.deepEqual(demo(path).args.recipients.to, ['lee@example.com']);
  for (const action of [model.send, editRequest(detail, 'Plans'), discardRequest(detail, 'Already handled'), attachRequest(detail, 'schedule.txt')]) {
    assert.equal(demo(action.url, action.request).status, 501);
  }
});

const [file] = demo('/api/outbox/ob-4417').args.attachments;
const bytes = await demo('/api/outbox/ob-4417/file?name=' + encodeURIComponent(file.name)).arrayBuffer();
check('the viewer receives the file the demo pins', () => {
  assert.equal(bytes.byteLength, file.size);
  assert.equal(createHash('sha256').update(new Uint8Array(bytes)).digest('hex'), file.sha256);
});


check('a brief holds the whole live list and needs each additional address', () => {
  const d = {...reply,work:{allowed:['alex@example.edu'],outside:[],blanks:[]}};
  const live = {...read,cc:['a@example.test','b@example.test']};
  assert.equal(draftCard(d).send,null);
  assert.equal(draftCard(d,live,['a@example.test']).send,null);
  const {send} = draftCard(d,live,live.cc);
  assert.deepEqual(JSON.parse(send.request.body),{recipients:{to:live.to,cc:live.cc},accepted:live.cc});
  assert.equal(draftCard({...d,work:{...d.work,request:'r'}},read).send,null);
});
check('the card names planned recipients left out and located files left behind', () => {
  const d={...reply,work:{allowed:['alex@example.edu','fern@example.test'],outside:[],blanks:[],located:['fern.pdf']}};
  assert.deepEqual(draftCard(d).missing,[]);
  const review=draftCard(d,{...read,cc:['elm@example.test']});
  assert.deepEqual(review.extras,['elm@example.test']);
  assert.deepEqual(review.missing,['fern@example.test']);
  assert.deepEqual(review.unattached,['fern.pdf']);
  const attached={...d,args:{...d.args,attachments:[{name:'fern.pdf',size:6,sha256:'a'.repeat(64)}]}};
  assert.deepEqual(draftCard(attached,{...read,cc:['FERN@example.test']}).missing,[]);
  assert.deepEqual(draftCard(attached,read).unattached,[]);
  assert.match(source('DraftCard.svelte'),/each missing as address/);
  assert.match(source('DraftCard.svelte'),/each unattached as file/);
});
check('a planned request can be reconciled directly from Sent', () => {
  const d={...reply,delivery_uncertain:true,work:{request:'room'}};
  for(const outcome of ['not-delivered','delivered']) {
    const req=reconcileRequest(d,outcome,'');
    assert.equal(req.url,'/api/outbox/d1/reconcile');
    assert.match(JSON.parse(req.request.body).evidence,/Sent/);
    assert.equal(JSON.parse(req.request.body).outcome,outcome);
  }
  assert.equal(reconcileRequest({...d,work:null},'delivered',''),null);
});
check('an owner fill replaces the named blank in both fields without interpreting the value', () => {
  const d={...reply,args:{...reply.args,body_markdown:'Ask {{who}}',subject:'To {{ WHO }}'},work:{allowed:read.to,outside:[],blanks:['who']}};
  assert.equal(draftCard(d,read).send,null);
  assert.deepEqual(draftCard(d,read).blanks,['who']);
  const {args}=JSON.parse(fillRequest(d,'who','$&').request.body);
  assert.equal(args.subject,'To $&');
  assert.equal(args.body_markdown,'Ask $&');
  assert.ok(draftCard({...d,args},read).send);
});

const file_id = 'doc_fixture_123456789012345';
const doc = { id: 'edit', tool: 'docs__docs_replace', status: 'pending', headline: 'OLD',
  args: { file_id, find: 'sky', replace: 'sea' }, taint: { untrusted: true },
  sources: ['docs_create','docs_read','comments','mail_get_thread'].map(tool => ({tool, text:'Other words'})) };
check('a document has a name or a plain fallback, and keeps outside reads', () => {
  const card = draftCard({...doc, document_name:'Tide notes'});
  assert.equal(card.title,'Edit Tide notes');
  assert.equal(draftCard(doc).title,'Edit a document');
  assert.equal(card.warningText,'Written after reading outside content. Check the new text is what you want.');
  assert.equal(draftCard(reply).warningText,'Written after reading outside content. Check the recipients, links and times are yours.');
  assert.deepEqual(card.otherSources,doc.sources.slice(1));
  assert.equal(card.doc.matchCase,true);
  assert.deepEqual(JSON.parse(card.exact), doc.args);
});
check('a long replacement shows changed words in place without losing whitespace', () => {
  const find = 'Along the old ridge the moon glows.\nOver the valley the stars rise slowly.';
  const replace = find.replace('old','new').replace('slowly','quickly');
  const {changes} = draftCard({...doc,args:{file_id,find,replace}}).doc;
  for (const [field, text] of [['before',find],['after',replace]]) {
    assert.equal(changes.map(c => c.same ?? c[field]).join(''),text);
  }
  assert.deepEqual(changes.filter(c => !c.same).map(c => c.before), ['old','slowly']);
});
check('appends and sheet edits open the right file and keep literal text', () => {
  const append = draftCard({...doc,tool:'docs_append',args:{file_id,text:'**sky**'}});
  const sheet = draftCard({...doc,tool:'sheets_write',args:{file_id,range:'A1',values:[['=1+1']]}});
  assert.equal(append.doc.text,'**sky**');
  assert.ok(append.doc.url.endsWith('/document/d/'+file_id+'/edit'));
  assert.equal(sheet.doc.values[0][0],'=1+1');
  assert.ok(sheet.doc.url.endsWith('/spreadsheets/d/'+file_id+'/edit'));
});
check('a task link belongs to the exact draft and the tab follows the entry route', () => {
  const task = {source:'draft',id:'edit',task:'t1',name:'Plan the crossing'};
  const asks = [{...task,id:'other'},task];
  assert.equal(reviewTask(asks,'edit'), task);
  assert.equal(reviewTask(asks,'unknown'), null);
  assert.equal(documentOrigin(doc,'edit','tasks/waiting'),'tasks');
  assert.equal(documentOrigin(doc,'edit','mail/drafts'),null);
  assert.equal(documentOrigin(doc,null,'tasks'),null);
  assert.equal(documentOrigin(reply,reply.id,'tasks'),null);
});
console.log(`\n${passed} passed, 0 failed`);
