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

// Asks the vault for a challenge over one act and the passkey to sign it.
async function sign(act) {
  const { challenge, host } = await ask("/api/begin", act);
  const made = await navigator.credentials.get({
    publicKey: { challenge: decode(challenge), rpId: host, userVerification: "required" },
  });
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

async function enrol(code, name) {
  const { challenge, host } = await ask("/api/enrol/begin", { code, name });
  const made = await navigator.credentials.create({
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
  });
  await ask("/api/enrol/finish", {
    challenge,
    enrolment: {
      client_data: encode(made.response.clientDataJSON),
      authenticator_data: encode(made.response.getAuthenticatorData()),
    },
  });
}

// The address as the vault keeps it: where the page is, and none of what
// follows, which can carry a search or a ticket.
function origin(address) {
  const url = new URL(address);
  if (url.protocol !== "https:") throw new Error("The address has to start with https://");
  return url.origin;
}

async function add() {
  const entry = {
    handle: `${$("vendor").value.trim()}/password`,
    username: $("account").value.trim(),
    origins: [origin($("address").value.trim())],
    uses: [],
    hops: [],
    carried: null,
  };
  const answer = await fetch("/api/add", {
    method: "POST",
    headers: {
      "content-type": "application/octet-stream",
      "x-vault-token": token,
      "x-vault-entry": encode(new TextEncoder().encode(JSON.stringify(entry))),
    },
    body: new TextEncoder().encode($("password").value),
  });
  const said = await answer.json();
  if (answer.status === 401) close();
  if (!answer.ok) throw new Error(said.error);
  return said.added;
}

const lines = (id) => $(id).value.split("\n").map((l) => l.trim().toLowerCase()).filter(Boolean);

// The site as the form says it. The host it starts at is always its own.
function siteFrom() {
  const start = new URL($("site-start").value.trim());
  return {
    name: $("site-name").value.trim(),
    start: origin(start.href),
    path: start.pathname,
    hosts: [...new Set([start.hostname, ...lines("site-hosts")])],
    assets: [...new Set(lines("site-assets"))],
    account: $("site-account").value.trim(),
  };
}

// Shown in the vault's own words, for the owner to read before signing.
async function review(site, shown) {
  const { says } = await ask("/api/site", site);
  const card = element("div", "", "card");
  card.append(element("pre", says));
  if (shown) card.append(element("p", "This replaces the site as it is now.", "why"));
  card.append(button("Enrol this site", async () => {
    await sign({ act: "site", site, shown });
    $("site").reset();
    $("siting").open = false;
    $("review").replaceChildren();
    await show();
    say(`Enrolled ${site.name}.`);
  }, "main"));
  $("review").replaceChildren(card);
  card.scrollIntoView({ block: "nearest" });
}

function edit(site) {
  $("site-name").value = site.name;
  $("site-start").value = site.start + site.path;
  $("site-hosts").value = site.hosts.join("\n");
  $("site-assets").value = site.assets.join("\n");
  $("site-account").value = site.account;
  $("siting").open = true;
  $("site-name").focus();
}

function close() {
  token = null;
  if (live) askLive("/api/view/close").catch(() => {});
  liveOver();
  $("site").reset();
  $("siting").open = false;
  $("review").replaceChildren();
  $("sites").replaceChildren();
  // A password half typed is not left in a closed page.
  $("add").reset();
  $("adding").open = false;
  clearTimeout(closing);
  $("entries").replaceChildren();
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

let enrolled = [];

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

async function show() {
  const { entries, sites, sites_unreadable, passkeys, unreadable } = await ask("/api/listing");
  enrolled = sites;
  const cards = entries.map((entry) => {
    const card = element("div", "", "card");
    card.append(element("pre", entry.says));
    if (entry.cannot) card.append(element("p", `It cannot be approved: ${entry.cannot}`, "why"));
    if (!entry.approved && !entry.cannot) {
      card.append(button("Approve", async () => {
        const { handle, shown, definition } = entry;
        await sign({ act: "approve", handle, shown, definition });
        await show();
        say(`Approved ${handle}.`);
      }, "main"));
    }
    card.append(button("Remove", async () => {
      const { handle, shown } = entry;
      await sign({ act: "remove", handle, shown });
      await show();
      say(`Removed ${handle}.`);
    }));
    return card;
  });
  for (const why of unreadable) cards.push(element("p", why, "why"));
  if (!cards.length) cards.push(element("p", "The vault holds no entries."));
  $("entries").replaceChildren(...cards);
  const shownSites = sites.map(({ site, says, shown }) => {
    const card = element("div", "", "card");
    card.append(element("pre", says));
    card.append(button("Open", () => openLive(site.name, shown)));
    card.append(button("Change", async () => edit(site)));
    card.append(button("Remove", async () => {
      await sign({ act: "drop_site", name: site.name, shown });
      await show();
      say(`Removed the site ${site.name}.`);
    }));
    return card;
  });
  if (sites_unreadable) shownSites.push(element("p", sites_unreadable));
  else if (!sites.length) shownSites.push(element("p", "No site is set up."));
  $("sites").replaceChildren(...shownSites);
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
    say(e.name === "NotAllowedError" ? "The passkey was not used." : e.message, true);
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

$("add").addEventListener("submit", (event) => {
  event.preventDefault();
  run(async () => {
    const added = await add();
    $("add").reset();
    $("adding").open = false;
    await show();
    say(`Added ${added}. Approve it to let the vault use it.`);
  });
});

$("site").addEventListener("submit", (event) => {
  event.preventDefault();
  run(async () => {
    const site = siteFrom();
    const now = enrolled.find((e) => e.site.name === site.name);
    await review(site, now ? now.shown : null);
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
