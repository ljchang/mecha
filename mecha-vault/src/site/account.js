// Whether the page shows `account` whole. An address that ends in the
// owner's is someone else's. Text that only touches it on the page's own
// markup, as an avatar's letter does, is told apart by what is seen: another
// block, a line break or a gap. A break in the markup alone is none.
(account) => {
  const before = /[\p{L}\p{N}._%+-]$/u;
  const after = /^[.-]?[\p{L}\p{N}_%+]/u;
  const places = (text) => {
    const at = [];
    for (let i = text.indexOf(account); i >= 0; i = text.indexOf(account, i + 1)) at.push(i);
    return at;
  };
  const seen = document.body.innerText.toLowerCase();
  const end = account.length;
  if (places(seen).some((i) => !before.test(seen.slice(Math.max(0, i - 2), i))
    && !after.test(seen.slice(i + end)))) return true;

  const nodes = [];
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const node = walk.currentNode;
    const of = node.parentElement;
    if (node.data.trim() && !of.closest('script,style,noscript,template')
      && of.checkVisibility({ visibilityProperty: true })) nodes.push(node);
  }
  const block = (node) => {
    let of = node.parentElement;
    while (of !== document.body && /^(inline|contents)/.test(getComputedStyle(of).display)) of = of.parentElement;
    return of;
  };
  const box = (node, from, to) => {
    const range = document.createRange();
    range.setStart(node, from);
    range.setEnd(node, to);
    return range.getBoundingClientRect();
  };
  // Whether the end of one node and the start of the next are seen apart.
  const apart = (one, next) => {
    if (block(one) !== block(next)) return true;
    const between = document.createRange();
    between.setStartAfter(one);
    between.setEndBefore(next);
    if (between.cloneContents().querySelector('br')) return true;
    const a = box(one, one.length - 1, one.length);
    const b = box(next, 0, 1);
    return a.top < b.bottom && b.top < a.bottom && b.left - a.right >= 3;
  };
  return nodes.some((node, n) => {
    const text = node.data.toLowerCase();
    if (text.length !== node.length) return false;
    return places(text).some((i) => {
      const head = text.slice(0, i);
      const tail = text.slice(i + end);
      if (before.test(head) || after.test(tail)) return false;
      const last = nodes[n - 1];
      const next = nodes[n + 1];
      const joined = last && !head && before.test(last.data);
      // A dot at the end may go on in the next node.
      const goes = next && /^[.-]?$/.test(tail) && after.test(tail + next.data);
      return (!joined || apart(last, node)) && (!goes || apart(node, next));
    });
  });
}
