// Run with `node test/compose-files.mjs`.
import { pickRefusal, base64Of, forRequest, MAX_TOTAL_BYTES } from '../src/lib/compose-files.js';

let passed = 0, failed = 0;
const t = (name, ok) => { if (ok) passed++; else { failed++; console.log(`  FAIL  ${name}`); } };

const f = (name, size = 10) => ({ name, size, data: 'eA==' });
t('files that fit are taken', pickRefusal([f('a.pdf')], [f('b.pdf')]) === null);
t('two files with one name are refused, case aside', /named A\.pdf/.test(pickRefusal([f('a.pdf')], [f('A.pdf')])));
t('names that collide once the server tames them are refused here', /named a_b\.csv/.test(pickRefusal([f('a b.csv')], [f('a_b.csv')])));
t('past the cap is refused with the total said', /25\.0 MB/.test(pickRefusal([f('a', MAX_TOTAL_BYTES)], [f('b', 1)])));
t('more than twenty files is refused', /at most 20/.test(pickRefusal([], Array.from({ length: 21 }, (_, i) => f(`f${i}`)))));
t('bytes become base64', base64Of(new TextEncoder().encode('a,b').buffer) === 'YSxi');
t('a large buffer does not overflow', base64Of(new Uint8Array(200_000).buffer).length === Math.ceil(200_000 / 3) * 4);
t('the request carries names and bytes, not sizes', JSON.stringify(forRequest([f('a.pdf')])) === '[{"name":"a.pdf","data":"eA=="}]');

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
