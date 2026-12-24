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

export function work(req) {
  const {thread,act}=req;
  const key=JSON.stringify(thread);
  if (act==='height') { height = req.height; return {}; }
  if (!plans.has(key)) {
    const offer = mail.find(m => m.thread_id === thread.thread_id)?.bucket === 'respond';
    plans.set(key, {status:offer?'offered':null,offer:offer?'Work out a reply together?':null, version:0, messages:[],changed:[]});
  }
  const p=plans.get(key);
  if (act==='decline') { p.status='dropped'; p.offer=null; }
  if (['plan','take'].includes(act)) {
    p.offer=null;
    p.status='proposed';
    p.brief=example(thread);
    p.messages=[{text:thread.thread_id === 'thr-paper' ? 'I found two Hyper studies. Is it the one about timing? Which data link should I use?' : 'I suggested a short reply. How does that sound?'}];
  }
  if (act==='revise') {
    p.messages.push({owner:true,text:req.text});
    p.kept=p.changed.filter(k=>['preview','steps'].includes(k));
    if (!p.kept.includes('steps')) p.brief.steps[0].text='Look in the earlier mail for the study you specified.';
    if (!p.kept.includes('preview')) p.brief.preview.text=p.brief.preview.text.replace('Hyper preprint','Hyper preprint about '+req.text.split(/about /i).at(-1).trim());
    p.messages.push({text:p.kept.length?'I kept your edits and noted the correction.':'I changed which paper to look for.'});
  }
  if (act==='edit') {
    p.changed=Object.keys(req.brief).filter(k => p.changed.includes(k) || JSON.stringify(req.brief[k])!==JSON.stringify(p.brief[k]));
    p.brief=req.brief;
  }
  if (act==='agree') p.status='approved';
  if (!['view','shown'].includes(act)) p.version++;
  return {...p,height};
}
