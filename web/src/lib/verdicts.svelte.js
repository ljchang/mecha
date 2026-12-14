// The verdict state one chat page holds (IMAGE-LEARNING-DESIGN.md step 1):
// the tap standing on each picture, a note where a report failed, and the
// versions each card has shown. The rules are `verdict.js`'s; this is the
// reactive holder both chat pages share, so neither grows its own copy.
//
// `cfg`: `post` (the page's fetch), `on()` whether image learning is shown
// and this chat records (never an incognito one), `chat()` the chat's key,
// `url(suffix)` this chat's door for `/picture/act` or `/picture/taps`, and
// `unlock()` a locked persona's token or null. Every answer is dropped
// when the page has moved to another chat since it was asked.
import { allPictures, besideOf, noteFor, noteSeen, pressed, recordAct, standingTaps, withTap } from './verdict.js';

export class PictureVerdicts {
  taps = $state(new Map());
  notes = $state(new Map());
  #seen = new Map();
  #cfg;
  // An ask is taken only if no act was out at any moment while it was: the
  // server may read the store for the ask before an act's line lands,
  // whichever of the two was sent first, and that answer would un-press a
  // thumb the owner just pressed. `#epoch` moves when an act is sent and
  // when it is answered; an ask crossed by either is dropped and asked
  // again once the acts have settled (`#owed`), so a page tapped while it
  // loaded still learns what stands on its other pictures. Of two asks,
  // the later is the one taken (`#asks`).
  #epoch = 0;
  #acting = 0;
  #asks = 0;
  #owed = null;
  #pressing = new Set();

  constructor(cfg) {
    this.#cfg = cfg;
  }

  // A chat left: its taps and notes are not the next one's.
  reset() {
    this.taps = new Map();
    this.notes = new Map();
    this.#seen = new Map();
    this.#owed = null;
  }

  // The cards as they show now (`pictureVersions(...).groups`, and the
  // version stepped to per card).
  saw(groups, chosen) {
    noteSeen(this.#seen, groups, chosen);
  }

  // Ask what stands on the pictures the page shows. A failed ask keeps what
  // the page had: "could not ask" is not "no taps".
  async load(groups) {
    const cfg = this.#cfg;
    const chat = cfg.chat();
    const paths = allPictures(groups);
    if (!cfg.on() || !chat || !paths.length) return;
    if (this.#acting) {
      this.#owed = groups;
      return;
    }
    const ask = ++this.#asks;
    const epoch = this.#epoch;
    const said = await standingTaps(cfg.post, cfg.url('/picture/taps'), paths, cfg.unlock());
    if (cfg.chat() !== chat || ask !== this.#asks) return;
    if (epoch !== this.#epoch) return this.load(groups);
    if (said.ok) this.taps = said.taps;
  }

  async #act(path, kind, extra = {}) {
    const cfg = this.#cfg;
    const chat = cfg.chat();
    if (!cfg.on() || !chat) return null;
    this.#epoch++;
    this.#acting++;
    const said = await recordAct(cfg.post, cfg.url('/picture/act'), { path, kind, unlock: cfg.unlock(), ...extra });
    this.#acting--;
    this.#epoch++;
    // The ask that waited on an act, now that none is out. Before the
    // chat check: `reset` drops the one a chat left behind, so one owed
    // here is the chat's that is open now, whichever this act was for.
    // Not awaited: the card's chips follow the tap, not the ask.
    if (!this.#acting && this.#owed) {
      const owed = this.#owed;
      this.#owed = null;
      this.load(owed);
    }
    if (cfg.chat() !== chat) return null;
    const note = noteFor(said);
    const notes = new Map(this.notes);
    if (note) notes.set(path, note);
    else notes.delete(path);
    this.notes = notes;
    if (said.ok && said.tap !== undefined) this.taps = withTap(this.taps, path, said.tap);
    return said;
  }

  // 👍 or 👎: the same thumb again takes it back. One at a time per
  // picture: a second press before the first is answered would be read
  // against a tap that is about to change, and written as a duplicate.
  async press(path, thumb) {
    if (this.#pressing.has(path)) return null;
    this.#pressing.add(path);
    try {
      return await this.#act(path, pressed(this.taps.get(path), thumb));
    } finally {
      this.#pressing.delete(path);
    }
  }

  // The fault chip after a 👎.
  reason(path, reason) {
    return this.#act(path, 'down', { reason });
  }

  // A download or a save to the library.
  did(path, kind) {
    return this.#act(path, kind);
  }

  // A Redraw the server took (IL10): the version showing lost to the one
  // being drawn, unless the reason is `another`. No reason is still a
  // redraw, and reads as a fault nobody named. Never a tap: the thumbs on
  // the card stay as they were.
  redrew(path, reason = null) {
    return this.#act(path, 'redraw', reason ? { reason } : {});
  }

  // A Continue or an Edit the server took: the version was good enough to
  // build on, and it was picked over the versions shown beside it (§4.2).
  async builtOn(path, kind, groups) {
    const beside = besideOf(groups, this.#seen, path);
    await this.#act(path, kind);
    if (beside.length) await this.#act(path, 'pick', { beside });
  }
}
