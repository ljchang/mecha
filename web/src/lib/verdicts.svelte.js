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
  // Counts every act and every ask: an ask answered across either is stale
  // (it was read before the tap it would overwrite) and is dropped.
  #asked = 0;

  constructor(cfg) {
    this.#cfg = cfg;
  }

  // A chat left: its taps and notes are not the next one's.
  reset() {
    this.taps = new Map();
    this.notes = new Map();
    this.#seen = new Map();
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
    const asked = ++this.#asked;
    const said = await standingTaps(cfg.post, cfg.url('/picture/taps'), paths, cfg.unlock());
    if (cfg.chat() !== chat || asked !== this.#asked || !said.ok) return;
    this.taps = said.taps;
  }

  async #act(path, kind, extra = {}) {
    const cfg = this.#cfg;
    const chat = cfg.chat();
    if (!cfg.on() || !chat) return null;
    this.#asked++;
    const said = await recordAct(cfg.post, cfg.url('/picture/act'), { path, kind, unlock: cfg.unlock(), ...extra });
    if (cfg.chat() !== chat) return null;
    const note = noteFor(said);
    const notes = new Map(this.notes);
    if (note) notes.set(path, note);
    else notes.delete(path);
    this.notes = notes;
    if (said.ok && said.tap !== undefined) this.taps = withTap(this.taps, path, said.tap);
    return said;
  }

  // 👍 or 👎: the same thumb again takes it back.
  press(path, thumb) {
    return this.#act(path, pressed(this.taps.get(path), thumb));
  }

  // The fault chip after a 👎.
  reason(path, reason) {
    return this.#act(path, 'down', { reason });
  }

  // A download or a save to the library.
  did(path, kind) {
    return this.#act(path, kind);
  }

  // A Continue or an Edit the server took: the version was good enough to
  // build on, and it was picked over the versions shown beside it (§4.2).
  async builtOn(path, kind, groups) {
    const beside = besideOf(groups, this.#seen, path);
    await this.#act(path, kind);
    if (beside.length) await this.#act(path, 'pick', { beside });
  }
}
