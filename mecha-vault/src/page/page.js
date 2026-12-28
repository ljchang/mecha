"use strict";
// Everything from the vault is set as text and never as markup. The token
// is held in this variable alone, so a reload closes the vault.
let token = null;
let closing = null;

const $ = (id) => document.getElementById(id);

function say(text, bad = false) {
  $("status").textContent = text;
  $("status").classList.toggle("bad", bad);
  // The site's window covers the page, so it says it there as well.
  $("live-note").textContent = text;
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

const passwordless = () => field("how") === "email";

function showMethod() {
  const mail = field("how") !== "password";
  const link = field("kind") === "link";
  $("email-fields").hidden = !mail;
  $("code-fields").hidden = link;
  $("link-fields").hidden = !link;
  $("sender").disabled = !mail;
  $("length").disabled = !mail || link;
  $("sender").required = mail;
  $("length").required = mail && !link;
  $("link-path").required = mail && link;
  $("login").type = mail ? "email" : "text";
  $("password-field").hidden = $("origin-field").hidden = passwordless();
  $("kept").hidden = passwordless() || !passwordOf(field("name-of"));
  $("review").replaceChildren();
}

$("how").onchange = $("kind").onchange = showMethod;
$("address").oninput = () => {
  try { $("link-host").placeholder = address(field("address")).hostname; }
  catch { $("link-host").placeholder = "The site's start host"; }
};

function setup(url) {
  const name = field("name-of");
  const login = field("login");
  const kind = field("kind");
  const wants = kind === "code"
    ? { kind, length: Number(field("length")), digits: field("alphabet") === "digits" }
    : { kind, host: field("link-host").toLowerCase() || url.hostname, path: field("link-path") };
  const [site, entry] = [siteOf(name), passwordOf(name)];
  return {
    site: {
      name,
      start: url.origin,
      path: url.pathname,
      hosts: [...new Set([url.hostname, ...lines("hosts")])],
      assets: [...new Set(lines("assets"))],
      account: field("shows") || login,
      login: passwordless() ? login : undefined,
      emailed: field("how") === "password" ? undefined : { from: field("sender"), wants },
    },
    was_site: site ? site.shown : null,
    remove_allowed: changing === name
      ? [...$("allowed").querySelectorAll("input:checked")].map((box) => Number(box.value))
      : [],
    entry: passwordless() ? undefined : {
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
    body: new TextEncoder().encode(all.entry ? $("password").value : ""),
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
  showMethod();
  $("address").oninput();
  $("allowed").replaceChildren();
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
    found.kinds?.forEach((kind, i) => {
      const label = element("label", "");
      const box = document.createElement("input");
      box.type = "checkbox";
      box.value = String(i);
      label.append(box, document.createTextNode(' Remove permission for ' + kind));
      $("allowed").append(label);
    });
    $("address").value = site.start + site.path;
    $("hosts").value = site.hosts.join("\n");
    $("assets").value = site.assets.join("\n");
    if (site.login || !entry) $("login").value = site.login || site.account;
    if (site.account !== $("login").value) $("shows").value = site.account;
    if (site.emailed) {
      const { from, wants } = site.emailed;
      $("how").value = site.login ? "email" : "both";
      $("sender").value = from;
      $("kind").value = wants.kind;
      if (wants.kind === "code") {
        $("length").value = wants.length;
        $("alphabet").value = wants.digits ? "digits" : "mixed";
      } else {
        $("link-host").value = wants.host;
        $("link-path").value = wants.path;
      }
    }
    looked = entry || site.login ? address($("address").value).href : null;
  }
  $("address").oninput();
  showMethod();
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
  $("live").close();
  $("keys").value = "";
  const screen = $("screen");
  screen.getContext("2d").clearRect(0, 0, screen.width, screen.height);
  if (why) say(why);
}

async function draw(picture, dots) {
  const bytes = Uint8Array.from(atob(picture), (c) => c.charCodeAt(0));
  const image = await createImageBitmap(new Blob([bytes], { type: "image/jpeg" }));
  const screen = $("screen");
  if (screen.width !== image.width || screen.height !== image.height) {
    screen.width = image.width;
    screen.height = image.height;
  }
  // All of it, in its own shape: a window is not made anew when the page is
  // made smaller, as a phone's is when it is turned.
  const { clientWidth, clientHeight } = $("stage");
  screen.style.width = `${Math.min(image.width / dots, clientWidth, clientHeight * image.width / image.height)}px`;
  screen.getContext("2d").drawImage(image, 0, 0);
}

// An address without what follows its path, which is long and says nothing.
function place(text) {
  try {
    const url = new URL(text);
    return url.host + url.pathname;
  } catch {
    return text;
  }
}

// Hosts the site wanted and did not get: a page may not work without them.
function showUnlisted(hosts) {
  $("live-unlisted").hidden = !hosts.length;
  $("live-unlisted").querySelector("summary").textContent = `Blocked: ${hosts.length} ${hosts.length === 1 ? "address" : "addresses"} not on this site's list`;
  $("live-unlisted").querySelector("p").textContent = hosts.join(", ");
}

async function watchLive(mine) {
  let misses = 0;
  let seen = null;
  while (live === mine) {
    const size = { width: $("stage").clientWidth, height: $("stage").clientHeight };
    let rest = 0;
    try {
      const said = await askLive("/api/view/look", { ...size, seen });
      if (live !== mine) return;
      misses = 0;
      if (said.state === "closed") return liveOver(said.why);
      if (said.state === "starting") {
        liveSays("Starting the site's browser…");
        rest = 250;
      } else if (said.state === "checking") {
        liveSays("Checking whether the vault is signed in now…");
        rest = 250;
      } else if (said.window) {
        liveSays("Check the address, then sign in.");
        if (said.picture) await draw(said.picture, said.dots);
      } else if (said.picture) {
        liveSays(place(said.address));
        if (said.seen !== seen) await draw(said.picture, said.dots);
      } else liveSays(`Not shown: ${place(said.address)} is not one of the site's own pages.`);
      if (said.unlisted) showUnlisted(said.unlisted);
      seen = said.seen || null;
    } catch (error) {
      // A page between two addresses may miss a look. Many is a lost view.
      misses += 1;
      rest = 250;
      if (live === mine && misses > 20) return liveOver(error.message);
    }
    if (rest) await new Promise((next) => setTimeout(next, rest));
  }
}

// `mine` is a window the owner signs in to, where the vault does nothing.
async function openLive(name, shown, mine) {
  const size = { width: Math.max(0, Math.min(innerWidth - 24, 9999)), height: Math.max(0, Math.min(innerHeight - 90, 9999)) };
  const { view } = await sign(mine ? { act: "sign_in", name, shown, ...size } : { act: "view", name, shown });
  live = { token: view };
  waiting.length = 0;
  liveSays("Starting the site's browser…");
  const entry = passwordOf(name);
  $("live-fill").hidden = mine || !(siteOf(name)?.site.login || entry?.approved);
  $("live-back").hidden = $("live-check").hidden = false;
  if (mine) $("live-back").hidden = true;
  showUnlisted([]);
  $("live-note").textContent = "";
  $("live").showModal();
  $("keys").value = HOLDS;
  $("keys").focus();
  watchLive(live);
}

// What the owner does to the site, one after another and in order. What is
// typed while one is on its way goes as one.
const waiting = [];
let sending = false;
async function send(thing) {
  const last = waiting.at(-1);
  if (last && thing.text && last.text) last.text += thing.text;
  else if (last && thing.do === "scroll" && last.do === "scroll") last.dy += thing.dy;
  else waiting.push(thing);
  if (sending) return;
  sending = true;
  try {
    while (live && waiting.length) {
      const next = waiting.shift();
      if (next.text) await typeLive(next.text);
      else await askLive("/api/view/act", next);
    }
  } catch (e) {
    waiting.length = 0;
    say(e.message, true);
  } finally {
    sending = false;
  }
}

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
  if (!entry && !site.login) card.append(element("p", "No password is stored for it, so only you can sign in.", "why"));
  else if (entry?.cannot) card.append(element("p", `Its password cannot be approved: ${entry.cannot}`, "why"));
  else if (entry && !entry.approved) card.append(element("p", "Its password is not approved, so the vault does not use it.", "why"));
  if (entry && !entry.approved && !entry.cannot) card.append(approve(entry));
  card.append(button("Open", () => openLive(name, shown, false)));
  card.append(button("Sign in myself", () => openLive(name, shown, true)));
  card.append(button("Change", async () => edit(name)));
  card.append(button("Remove", async () => {
    const { left } = await sign({ act: "drop_site", name, shown, password: entry ? entry.shown : null });
    await show();
    if (left) say(`Removed ${name}. What its browser kept, which may be a sign-in, is still on the vault's disk: ${left}`, true);
    else say(`Removed ${name}, and all its browser kept.`);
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
    // By its words: browsers and extensions name this error differently.
    if (/request is already pending/i.test(e.message)) say("Another passkey question is open in this browser, often a password manager's. Reload the page, or use a private window, where extensions are off.", true);
    else if (e.name === "NotAllowedError") say("The passkey was not used.", true);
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
    if (!passwordless() && !$("password").value && !passwordOf(field("name-of"))) throw new Error("Type the password.");
    if (looked !== url.href) {
      let found = false;
      try {
        found = await look(url);
      } catch (e) {
        $("more").open = true;
        throw e;
      }
      if (!found && !passwordless()) {
        $("more").open = true;
        say("The vault found no sign-in there. Fill in where it asks for the password, then press Next.", true);
        return;
      }
    }
    await review(url);
  });
});

// A drag scrolls, as on any page a finger moves; anything less is a click.
const spot = (event) => {
  const box = $("screen").getBoundingClientRect();
  const at = (v, size) => Math.min(1, Math.max(0, v / size));
  return { x: at(event.clientX - box.left, box.width), y: at(event.clientY - box.top, box.height) };
};
let finger = null;
$("screen").addEventListener("pointerdown", (event) => {
  finger = { y: event.clientY, from: event.clientY, touch: event.pointerType === "touch", moved: false };
});
$("screen").addEventListener("pointermove", (event) => {
  if (!finger || !finger.touch) return;
  if (Math.abs(event.clientY - finger.from) > 8) finger.moved = true;
  if (!finger.moved) return;
  send({ do: "scroll", ...spot(event), dy: finger.y - event.clientY });
  finger.y = event.clientY;
});
$("screen").addEventListener("click", (event) => {
  const dragged = finger && finger.moved;
  finger = null;
  if (dragged) return;
  say("");
  send({ do: "click", ...spot(event) });
  $("keys").focus({ preventScroll: true });
});
$("screen").addEventListener("wheel", (event) => {
  event.preventDefault();
  send({ do: "scroll", ...spot(event), dy: event.deltaMode ? event.deltaY * 20 : event.deltaY });
}, { passive: false });

// The field always holds one character, so that a phone's delete key, which
// says nothing of itself, can be told by its going.
const HOLDS = " ";
function takeKeys() {
  const { value } = $("keys");
  if (value === HOLDS) return;
  $("keys").value = HOLDS;
  if (value === "") send({ do: "key", key: "Backspace" });
  else send({ text: value.startsWith(HOLDS) && value.length > 1 ? value.slice(1) : value });
}
// A word still being put together, as an accent or another script is, is
// sent when it is done.
$("keys").addEventListener("input", (event) => event.isComposing || takeKeys());
$("keys").addEventListener("compositionend", takeKeys);
$("keys").addEventListener("keydown", (event) => {
  const { key } = event;
  const whole = (event.metaKey || event.ctrlKey) && key.toLowerCase() === "a";
  const sent = ["Enter", "Tab", "Escape", "Backspace", "Delete", "Home", "End", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"];
  if (key === "Tab" && event.shiftKey) return;
  if (!whole && !sent.includes(key)) return;
  event.preventDefault();
  send({ do: "key", key: whole ? "SelectAll" : key });
});
// Escape is the site's, and does not close its window.
$("live").addEventListener("cancel", (event) => event.preventDefault());

$("live-fill").addEventListener("click", () => run(async () => {
  await askLive("/api/view/fill");
  $("keys").focus({ preventScroll: true });
}));
$("live-back").addEventListener("click", () => send({ do: "back" }));
$("live-check").addEventListener("click", () =>
  run(async () => {
    const said = await askLive("/api/view/check");
    if (said.state === "closed") return liveOver(said.why);
    // The window is gone, and a look says what came of it.
    $("live-check").hidden = true;
    liveSays("Checking whether the vault is signed in now…");
  }));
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
