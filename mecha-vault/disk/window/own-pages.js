// Keeps the owner's sign-in window to the site's own pages
// (docs/SITE-SESSIONS-DESIGN.md §3.4). `rules.json` blocks every main page;
// this lets the site's own through for one session, closes the tabs the last
// session left, and says so, which is when the wall first lets the browser
// out (`site/screen.rs`). Then it opens the site.
const wall = "http://127.0.0.1:3129";

async function say(what) {
  const heard = await fetch(`${wall}/${what}`, { method: "POST" });
  if (!heard.ok) throw new Error(`the wall did not hear ${what}`);
}

async function open() {
  const { own, start } = await (await fetch(`${wall}/own`, { cache: "no-store" })).json();
  const rules = chrome.declarativeNetRequest;
  const old = (await rules.getSessionRules()).map((rule) => rule.id);
  await rules.updateSessionRules({
    removeRuleIds: old,
    addRules: own.map((regexFilter, at) => ({
      id: at + 1,
      priority: 2,
      action: { type: "allow" },
      condition: { resourceTypes: ["main_frame"], regexFilter },
    })),
  });
  const before = await chrome.tabs.query({});
  const blank = await chrome.tabs.create({ url: "about:blank" });
  await chrome.tabs.remove(before.map(({ id }) => id));
  await say("ruled");
  // In a tab of its own: in one that was blank, what the owner types first
  // goes to the address bar.
  await chrome.tabs.create({ url: start });
  await chrome.tabs.remove(blank.id);
  await say("ready");
}

let opened;
const once = () => (opened ??= open());
chrome.runtime.onInstalled.addListener(once);
chrome.runtime.onStartup.addListener(once);
