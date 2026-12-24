"use strict";
// Everything from the vault is set as text and never as markup. The token
// is held in this variable alone, so a reload closes the vault.
let token = null;
let closing = null;

const $ = (id) => document.getElementById(id);

function say(text, bad = false) {
  $("status").textContent = text;
  $("status").classList.toggle("bad", bad);
}

function encode(buffer) {
  let text = "";
  for (const byte of new Uint8Array(buffer)) text += String.fromCharCode(byte);
  return btoa(text).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

function decode(text) {
  const plain = atob(text.replaceAll("-", "+").replaceAll("_", "/"));
  return Uint8Array.from(plain, (c) => c.charCodeAt(0));
}

async function ask(path, body = {}) {
  const headers = { "content-type": "application/json" };
  if (token) headers["x-vault-token"] = token;
  const answer = await fetch(path, { method: "POST", headers, body: JSON.stringify(body) });
  const said = await answer.json();
  if (answer.status === 401) close();
  if (!answer.ok) throw new Error(said.error);
  return said;
}

// One question to the passkey at a time, and none left behind. A password
// manager's extension stands in for the browser's own function, and may
// leave a question of its own open after answering, which then refuses the
// next one. Ending the signal takes that one back too.
let asking = null;
async function passkey(ask) {
  if (asking) asking.abort();
  const mine = new AbortController();
  asking = mine;
  try {
    return await ask(mine.signal);
  } finally {
    mine.abort();
    if (asking === mine) asking = null;
  }
}

// The passkey's answer to a challenge the vault gave over one thing.
async function answer({ challenge, host }) {
  const made = await passkey((signal) => navigator.credentials.get({
    signal,
    publicKey: { challenge: decode(challenge), rpId: host, userVerification: "required" },
  }));
  return ask("/api/finish", {
    challenge,
    signed: {
      id: encode(made.rawId),
      client_data: encode(made.response.clientDataJSON),
      authenticator_data: encode(made.response.authenticatorData),
      signature: encode(made.response.signature),
    },
  });
}

const sign = async (act) => answer(await ask("/api/begin", act));

async function enrol(code, name) {
  const { challenge, host } = await ask("/api/enrol/begin", { code, name });
  const made = await passkey((signal) => navigator.credentials.create({
    signal,
    publicKey: {
      challenge: decode(challenge),
      rp: { id: host, name: "mecha vault" },
      user: {
        id: new TextEncoder().encode("mecha-vault-owner"),
        name: "mecha vault",
        displayName: "mecha vault",
      },
      pubKeyCredParams: [{ type: "public-key", alg: -7 }],
      authenticatorSelection: { residentKey: "required", userVerification: "required" },
      attestation: "none",
    },
  }));
  await ask("/api/enrol/finish", {
    challenge,
    enrolment: {
      client_data: encode(made.response.clientDataJSON),
      authenticator_data: encode(made.response.getAuthenticatorData()),
    },
  });
}

const field = (id) => $(id).value.trim();
const lines = (id) => $(id).value.split("\n").map((l) => l.trim().toLowerCase()).filter(Boolean);

// As people type one: without its https, more often than not. What follows
// the path can carry a search or a ticket, and is dropped.
function address(text) {
  const url = new URL(/^[a-z]+:\/\//i.test(text) ? text : `https://${text}`);
  if (url.protocol !== "https:") throw new Error("The address has to start with https://");
  return url;
}

// What is in the vault now, as last shown, by the site's name.
let there = { sites: [], entries: [] };
const siteOf = (name) => there.sites.find((s) => s.site.name === name);
const passwordOf = (name) => there.entries.find((e) => e.handle === `${name}/password`);

// The address the fields under More are for, and the name being changed.
let looked = null;
let changing = null;

// Has the vault look at the site, and says whether that found everything.
async function look(url) {
  say("Looking at the site. This takes a few seconds…");
  const found = await ask("/api/find", { address: url.origin + url.pathname });
  if (!changing) $("name-of").value = found.name;
  $("signs-in").value = found.signs_in_at || "";
  $("hosts").value = found.hosts.join("\n");
  $("assets").value = found.assets.join("\n");
  looked = url.href;
  say("");
  if (found.more) say("The site asks for more addresses than a site may list. Some are left out.", true);
  return Boolean(found.signs_in_at);
}

function setup(url) {
  const name = field("name-of");
  const login = field("login");
  const [site, entry] = [siteOf(name), passwordOf(name)];
  return {
    site: {
      name,
      start: url.origin,
      path: url.pathname,
      hosts: [...new Set([url.hostname, ...lines("hosts")])],
      assets: [...new Set(lines("assets"))],
      account: field("shows") || login,
    },
    was_site: site ? site.shown : null,
    entry: {
      handle: `${name}/password`,
      username: login,
      origins: [address(field("signs-in")).origin],
      uses: [],
      hops: [],
      carried: null,
    },
    was_entry: entry ? entry.shown : null,
  };
}

// Shown in the vault's own words, for the owner to read before signing. The
// password is the whole body of its request, never inside JSON.
async function review(url) {
  const all = setup(url);
  const said = await fetch("/api/setup", {
    method: "POST",
    headers: {
      "content-type": "application/octet-stream",
      "x-vault-token": token,
      "x-vault-entry": encode(new TextEncoder().encode(JSON.stringify(all))),
    },
    body: new TextEncoder().encode($("password").value),
  });
  const asked = await said.json();
  if (said.status === 401) close();
  if (!said.ok) throw new Error(asked.error);
  const card = element("div", "", "card");
  card.append(element("pre", asked.says));
  if (all.was_site || all.was_entry) {
    card.append(element("p", `This replaces what is stored as ${all.site.name}.`, "why"));
  }
  card.append(button("Save with your passkey", async () => {
    // Good once: a prompt that was dismissed starts again from Next.
    $("review").replaceChildren();
    await answer(asked);
    clearForm();
    await show();
    say(`${all.site.name} is set up. The vault may sign in to it.`);
  }, "main"));
  $("review").replaceChildren(card);
  card.scrollIntoView({ block: "nearest" });
}

function clearForm() {
  $("site").reset();
  $("review").replaceChildren();
  $("more").open = false;
  $("kept").hidden = true;
  $("adding").open = false;
  looked = null;
  changing = null;
}

// The form with what is stored. A password alone still wants the look.
function edit(name) {
  clearForm();
  const [found, entry] = [siteOf(name), passwordOf(name)];
  changing = name;
  $("name-of").value = name;
  if (entry) {
    $("login").value = entry.account || "";
    $("signs-in").value = entry.origins[0] || "";
    $("address").value = entry.origins[0] || "";
  }
  if (found) {
    const { site } = found;
    $("address").value = site.start + site.path;
    $("hosts").value = site.hosts.join("\n");
    $("assets").value = site.assets.join("\n");
    if (site.account !== $("login").value) $("shows").value = site.account;
    if (!entry) $("login").value = site.account;
    looked = entry ? address($("address").value).href : null;
  }
  $("kept").hidden = !entry;
  $("adding").open = true;
  $("address").focus();
}

function close() {
  token = null;
  if (live) askLive("/api/view/close").catch(() => {});
  liveOver();
  // A password half typed is not left in a closed page.
  clearForm();
  there = { sites: [], entries: [] };
  $("sites").replaceChildren();
  clearTimeout(closing);
  $("entries").replaceChildren();
  $("others").hidden = true;
  $("passkeys").replaceChildren();
  $("invited").hidden = true;
  $("invited").textContent = "";
  $("opened").hidden = true;
  $("closed").hidden = false;
}

function element(kind, text, name) {
  const made = document.createElement(kind);
  if (text) made.textContent = text;
  if (name) made.className = name;
  return made;
}

function button(text, act, name) {
  const made = element("button", text, name);
  made.addEventListener("click", () => run(act));
  return made;
}

// The live view: one site at a time, with a token of its own.
let live = null;

async function askLive(path, body) {
  const answer = await fetch(path, {
    method: "POST",
    headers: { "content-type": "application/json", "x-vault-token": live.token },
    body: JSON.stringify(body || {}),
  });
  const said = await answer.json();
  if (!answer.ok) throw new Error(said.error);
  return said;
}

// What is typed is the whole request, never inside JSON.
async function typeLive(text) {
  const answer = await fetch("/api/view/type", {
    method: "POST",
    headers: { "content-type": "application/octet-stream", "x-vault-token": live.token },
    body: new TextEncoder().encode(text),
  });
  if (!answer.ok) throw new Error((await answer.json()).error);
}

// Set only when it changes, or a screen reader would say it over and over.
function liveSays(text) {
  if ($("live-says").textContent !== text) $("live-says").textContent = text;
}

function liveOver(why) {
  live = null;
  $("live").hidden = true;
  $("typing").reset();
  const screen = $("screen");
  screen.getContext("2d").clearRect(0, 0, screen.width, screen.height);
  if (why) say(why);
}

async function draw(picture) {
  const bytes = Uint8Array.from(atob(picture), (c) => c.charCodeAt(0));
  const image = await createImageBitmap(new Blob([bytes], { type: "image/jpeg" }));
  const screen = $("screen");
  screen.width = image.width;
  screen.height = image.height;
  screen.getContext("2d").drawImage(image, 0, 0);
}

async function watchLive(mine) {
  const width = Math.round($("live").clientWidth) || 390;
  const size = { width, height: width < 700 ? 640 : 800 };
  let misses = 0;
  while (live === mine) {
    try {
      const said = await askLive("/api/view/look", size);
      if (live !== mine) return;
      misses = 0;
      if (said.state === "closed") return liveOver(said.why);
      if (said.state === "starting") liveSays("Starting the site's browser…");
      else if (said.picture) {
        liveSays(said.address);
        await draw(said.picture);
      } else liveSays(`Not shown: ${said.address} is not one of the site's own pages.`);
    } catch (error) {
      // A page between two addresses may miss a look. Many is a lost view.
      misses += 1;
      if (live === mine && misses > 10) return liveOver(error.message);
    }
    await new Promise((next) => setTimeout(next, 400));
  }
}

async function openLive(name, shown) {
  const { view } = await sign({ act: "view", name, shown });
  live = { token: view };
  liveSays("Starting the site's browser…");
  $("live").hidden = false;
  $("live").scrollIntoView({ block: "start" });
  watchLive(live);
}

const hand = (act) => run(() => askLive("/api/view/act", act));

function approve(entry) {
  return button("Approve", async () => {
    const { handle, shown, definition } = entry;
    await sign({ act: "approve", handle, shown, definition });
    await show();
    say(`Approved ${handle}.`);
  }, "main");
}

// One the site list has no place for: a token, or a code's key.
function entryCard(entry, whole = true) {
  const card = element("div", "", "card");
  card.append(element("pre", entry.says));
  if (entry.cannot) card.append(element("p", `It cannot be approved: ${entry.cannot}`, "why"));
  if (whole && !entry.approved && !entry.cannot) card.append(approve(entry));
  card.append(button("Remove", async () => {
    const { handle, shown } = entry;
    await sign({ act: "remove", handle, shown });
    await show();
    say(`Removed ${handle}.`);
  }));
  return card;
}

// A site and its password, as the one thing they are to the owner.
function siteCard({ site, says, shown }) {
  const { name } = site;
  const entry = passwordOf(name);
  const card = element("div", "", "card");
  card.append(element("pre", entry ? `${says}\n${entry.says}` : says));
  if (!entry) card.append(element("p", "No password is stored for it, so only you can sign in.", "why"));
  else if (entry.cannot) card.append(element("p", `Its password cannot be approved: ${entry.cannot}`, "why"));
  else if (!entry.approved) card.append(element("p", "Its password is not approved, so the vault does not use it.", "why"));
  if (entry && !entry.approved && !entry.cannot) card.append(approve(entry));
  card.append(button("Open", () => openLive(name, shown)));
  card.append(button("Change", async () => edit(name)));
  card.append(button("Remove", async () => {
    await sign({ act: "drop_site", name, shown, password: entry ? entry.shown : null });
    await show();
    say(`Removed ${name}.`);
  }));
  return card;
}

function unfinished(entry, name) {
  // Setting it up approves it. Approved alone it would be for no site.
  const card = entryCard(entry, false);
  card.prepend(element("p", "Only its password is here. It is not set up yet.", "why"));
  card.append(button("Finish setting up", async () => edit(name), "main"));
  return card;
}

async function show() {
  const listing = await ask("/api/listing");
  const { entries, sites, sites_unreadable, passkeys, unreadable } = listing;
  there = listing;
  const cards = sites.map(siteCard);
  const others = [];
  for (const entry of entries) {
    const [name, kind] = entry.handle.split("/");
    if (kind === "password" && siteOf(name)) continue;
    // With the sites unreadable, none is said to be missing.
    if (kind === "password" && !sites_unreadable) cards.push(unfinished(entry, name));
    else others.push(entryCard(entry));
  }
  if (sites_unreadable) cards.push(element("p", sites_unreadable));
  else if (!cards.length) cards.push(element("p", "No site is set up."));
  for (const why of unreadable) others.push(element("p", why, "why"));
  $("sites").replaceChildren(...cards);
  $("entries").replaceChildren(...others);
  $("others").hidden = !others.length;
  $("passkeys").replaceChildren(...passkeys.map(({ id, name, at }) => {
    const card = element("div", "", "card");
    card.append(element("p", `${name}, set up ${at}`));
    card.append(button("Forget", async () => {
      await sign({ act: "forget", id });
      close();
      say(`Forgot ${name}.`);
    }));
    return card;
  }));
}

let busy = false;
async function run(act) {
  if (busy) return;
  busy = true;
  say("");
  try {
    await act();
  } catch (e) {
    const pending = e.name === "OperationError" && /pending/i.test(e.message);
    if (e.name === "NotAllowedError") say("The passkey was not used.", true);
    else if (pending) say("Another passkey question is open in this browser, often a password manager's. Reload the page, or use a private window, where extensions are off.", true);
    else say(e.message, true);
  } finally {
    busy = false;
  }
}

$("open").addEventListener("click", () => run(async () => {
  const opened = await sign({ act: "open" });
  token = opened.token;
  const end = () => {
    // Not in the middle of signing in to a site, which has its own limit.
    if (live) {
      closing = setTimeout(end, 5000);
      return;
    }
    close();
    say("The vault closed itself. Open it again to go on.");
  };
  closing = setTimeout(end, opened.seconds * 1000);
  await show();
  $("closed").hidden = true;
  $("opened").hidden = false;
}));

$("enrol").addEventListener("submit", (event) => {
  event.preventDefault();
  run(async () => {
    await enrol($("code").value, $("name").value);
    $("enrol").reset();
    say("This device is set up. Open the vault with its passkey.");
  });
});

$("site").addEventListener("submit", (event) => {
  event.preventDefault();
  run(async () => {
    $("review").replaceChildren();
    const url = address(field("address"));
    // Before the look, which takes a while. A name typed under More may be
    // one whose password is stored.
    if (!$("password").value && !passwordOf(field("name-of"))) throw new Error("Type the password.");
    if (looked !== url.href) {
      let found = false;
      try {
        found = await look(url);
      } catch (e) {
        $("more").open = true;
        throw e;
      }
      if (!found) {
        $("more").open = true;
        say("The vault found no sign-in there. Fill in where it asks for the password, then press Next.", true);
        return;
      }
    }
    await review(url);
  });
});

$("screen").addEventListener("click", (event) => {
  const box = $("screen").getBoundingClientRect();
  const at = (v, size) => Math.min(1, Math.max(0, v / size));
  hand({ do: "click", x: at(event.clientX - box.left, box.width), y: at(event.clientY - box.top, box.height) });
});

$("typing").addEventListener("submit", (event) => {
  event.preventDefault();
  const text = $("typed").value;
  $("typing").reset();
  if (text) run(() => typeLive(text));
});

for (const [label, act] of [
  ["Enter", { do: "key", key: "Enter" }],
  ["Next field", { do: "key", key: "Tab" }],
  ["Delete", { do: "key", key: "Backspace" }],
  ["Up", { do: "scroll", x: 0.5, y: 0.5, dy: -400 }],
  ["Down", { do: "scroll", x: 0.5, y: 0.5, dy: 400 }],
  ["Go back", { do: "back" }],
]) {
  $("keys").append(button(label, () => askLive("/api/view/act", act)), " ");
}

$("live-check").addEventListener("click", () =>
  run(async () => liveOver((await askLive("/api/view/check")).why)));
$("live-close").addEventListener("click", () =>
  run(async () => liveOver((await askLive("/api/view/close")).why)));

$("invite").addEventListener("click", () => run(async () => {
  const { code } = await sign({ act: "invite" });
  $("invited").textContent = `On the other device, open this page and enter ${code} within ten minutes.`;
  $("invited").hidden = false;
}));

$("close").addEventListener("click", () => {
  close();
  say("");
});
