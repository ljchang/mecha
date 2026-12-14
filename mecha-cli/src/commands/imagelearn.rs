//! `mecha imagelearn` — what learns from the owner's verdicts on pictures
//! (`docs/IMAGE-LEARNING-DESIGN.md`).
//!
//! `calibrate` is step 3: the replay judges (`picture_judges`) asked
//! of every picture the owner rated, and each judge's flags set beside the
//! owner's thumbs (`imagelearn::calibrate`). It decides nothing by itself:
//! the table is what the owner reads to say which judges may gate.
//!
//! - **Asked once.** A picture's reading is kept
//!   (`imagelearn/judged/`, private), so a second run asks only of the
//!   pictures rated since, and `--report` asks nothing. `--again` asks of
//!   every rated picture afresh: the way back from readings a judge could
//!   not finish (no face detector installed then, a record that did not
//!   read), since the last reading of a picture is the one that counts.
//! - **The picture is the pinned one**, read by its hash and checked
//!   against it, and its record is the one its own chat's scene store
//!   holds. A picture with no pin is not judged; one with no record is
//!   judged as far as it can be, and a judge that had nothing to read
//!   against cannot say.
//! - **SAM's count is asked too**, of the image server, for every rated
//!   picture whose reading has none (`picture_judges::count`): a top-up
//!   that does not ask the vision model again.
//! - **A model that cannot be reached leaves nothing behind.** A picture
//!   none of whose questions reached the judge is not kept, and three of
//!   those in a row stop the run. One the judge answered unreadably, or
//!   refused, is kept as the reading it is: asking again would get the
//!   same, and a reading that says nothing scores nothing.
//! - **It yields to the owner** as a replay's judges do: a hold per
//!   picture, taken only when no other process holds the model and no call
//!   is live, and never a load of a model the router does not hold.
//! - **Standard output carries counts only.** What a judge could not do is
//!   said on standard error, since those sentences name characters.

use super::replay_judge;
use crate::follow::Follower;
use crate::setup::PersonaUse;
use crate::GlobalOpts;
use anyhow::{bail, Context, Result};
use mecha_core::feature::Feature;
use mecha_core::imagelearn::calibrate::{self, Bar, Rated, Reading};
use mecha_core::imagelearn::{Store, Surface};
use mecha_core::picture_judges::ask::{EMPTY, UNREACHED};
use mecha_core::picture_judges::battery::{self as rj, Judgement};
use mecha_core::quarantine::QuarantinedPass;
use std::path::Path;

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// Ask the judges about every picture you rated that they have not seen,
    /// then show each judge's agreement with your thumbs.
    Calibrate {
        /// Ask nothing: show the table over what is already judged.
        #[arg(long, conflicts_with_all = ["again", "limit"])]
        report: bool,
        /// Ask about every rated picture again, also the ones already
        /// judged: after installing the face detector, or when earlier
        /// readings came back incomplete.
        #[arg(long)]
        again: bool,
        /// Judge at most this many pictures in this run, and count at most
        /// as many.
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        /// The table as JSON.
        #[arg(long)]
        json: bool,
    },
}

impl Args {
    /// Whether this run asks a model anything.
    pub fn runs_a_model(&self) -> bool {
        match self.cmd {
            Cmd::Calibrate { report, .. } => !report,
        }
    }
}

pub async fn execute(global: &GlobalOpts, args: Args) -> Result<()> {
    match args.cmd {
        Cmd::Calibrate {
            report,
            again,
            limit,
            json,
        } => calibrate(global, report, again, limit, json).await,
    }
}

async fn calibrate(
    global: &GlobalOpts,
    report: bool,
    again: bool,
    limit: Option<usize>,
    json: bool,
) -> Result<()> {
    // The verdicts are image learning's, and the judges read pictures with
    // image generation's own models: with either off, nothing is asked.
    super::features::require(Feature::ImageLearning)?;
    super::features::require(Feature::Image)?;
    let home = mecha_core::work::mecha_home()?;
    let store = Store::in_home(&home);
    let read = store.load()?;
    if read.unreadable > 0 {
        eprintln!(
            "note: {} line(s) of the verdicts did not read and are not counted (`mecha doctor`)",
            read.unreadable
        );
    }
    let rated = read.rated();
    if !report {
        let judged = store.judged()?;
        let waiting: Vec<&Rated> = rated
            .iter()
            .filter(|r| again || !judged.readings.contains_key(&r.sha))
            .collect();
        if !waiting.is_empty() {
            judge(global, &home, &store, &waiting, limit.unwrap_or(usize::MAX)).await?;
        }
        // The count is a top-up beside the table, never a reason not to
        // print it: what stopped it is said, and the table reads what
        // there is.
        if let Err(e) = count(&home, &store, &rated, again, limit.unwrap_or(usize::MAX)).await {
            eprintln!("note: SAM's count was not finished: {e:#}");
        }
    }
    let judged = store.judged()?;
    if judged.unreadable > 0 {
        eprintln!(
            "note: {} line(s) of the readings did not read and are not counted",
            judged.unreadable
        );
    }
    let table = calibrate::calibrate(&rated, &judged.readings, Bar::default());
    if json {
        println!("{}", serde_json::to_string_pretty(&table)?);
    } else {
        println!("{}", table.report());
    }
    Ok(())
}

/// The scene record of a rated picture, from its own chat's store.
fn scene_of(
    home: &Path,
    rated: &Rated,
    bytes: &[u8],
) -> std::result::Result<Option<mecha_core::scene::Scene>, String> {
    let slot = match (rated.surface, rated.persona.as_deref()) {
        (Surface::Persona, Some(persona)) => {
            mecha_core::scene::persona_slot(&home.join("personas"), persona, &rated.chat)
        }
        (Surface::Chat, _) => {
            let sessions = mecha_core::session::Session::default_dir()
                .map_err(|e| format!("the sessions folder: {e:#}"))?;
            mecha_core::scene::assistant_slot(&sessions, &rated.chat)
        }
        _ => return Err("the verdict names a surface this build does not know".into()),
    };
    slot.lookup_said(bytes)
}

/// How many pictures in a row may get nothing from the judge before the
/// run stops: the model server is down or answering with nothing, and going
/// on would only walk the list.
const SILENT_IN_A_ROW: usize = 3;

async fn judge(
    global: &GlobalOpts,
    home: &Path,
    store: &Store,
    waiting: &[&Rated],
    limit: usize,
) -> Result<()> {
    let follower = Follower::start(global.clone(), Box::new(|_| {})).await?;
    let router = follower.router_base();
    let model = follower.current().model.clone();
    // The replay's guard, in the replay's words: here there is no
    // `--allow-load`, and the way on is the model the router holds.
    super::replay_persona::guard_load(router.as_deref(), &model, false)
        .await
        .context(
            "the judges ask only the model the router already holds (there is no --allow-load \
             here): switch to one that sees pictures, or name the loaded one with -p",
        )?;
    if !crate::setup::persona_provider(&follower.current(), PersonaUse::Judge)?.vision() {
        bail!("{model} cannot see pictures, so it cannot judge them; name one that can (-m)");
    }
    let faces = replay_judge::load_faces().await?;
    let pass = QuarantinedPass::new(model.clone(), mecha_core::provider::LOCAL_MAX_TOKENS)
        .system(rj::SYSTEM)
        .no_thinking();
    eprintln!(
        "{} rated picture(s) to judge, asked of {model}",
        waiting.len()
    );
    let (mut kept, mut silent) = (0, 0);
    for (n, rated) in waiting.iter().enumerate() {
        if kept >= limit {
            break;
        }
        let at = n + 1;
        // Refused its pin when it was rated, or gone since: nothing to show
        // a judge, and nothing kept, so it is looked for again next run.
        let bytes = match store.pinned_bytes(&rated.sha) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                eprintln!("  picture {at}: not pinned, so not judged");
                continue;
            }
            Err(e) => {
                eprintln!("  picture {at}: {e:#}, so not judged");
                continue;
            }
        };
        let mut j = Judgement {
            judges: rj::JUDGES.into(),
            ..Judgement::default()
        };
        let scene = match scene_of(home, rated, &bytes) {
            Ok(Some(s)) => Some(s),
            Ok(None) => {
                j.errors.push("the picture has no scene record".into());
                None
            }
            Err(e) => {
                j.errors.push(e);
                None
            }
        };
        replay_judge::battery(
            &follower,
            router.as_deref(),
            &pass,
            faces.as_ref(),
            "picture judges",
            &mut j,
            bytes,
            None,
            scene,
        )
        .await?;
        for why in &j.errors {
            eprintln!("  picture {at}: {why}");
        }
        // What is kept is what the judge said of the picture. A question
        // that never reached it, or a picture it gave back nothing for, is
        // the model server's trouble: nothing is kept, the picture is asked
        // about again next time, and a run of them stops the run.
        let trouble = match heard(&j) {
            Heard::Said => None,
            Heard::Unreached => Some("the judge was not reached"),
            Heard::Nothing => Some("the judge answered nothing"),
        };
        if let Some(trouble) = trouble {
            silent += 1;
            if silent >= SILENT_IN_A_ROW {
                bail!(
                    "{model} gave no answer for {SILENT_IN_A_ROW} pictures in a row, so the \
                     run stopped: the model server is down, or its replies come back empty. \
                     {kept} reading(s) were kept, and the rest are asked again next time"
                );
            }
            eprintln!("  picture {at}: {trouble}, so nothing was kept");
            continue;
        }
        silent = 0;
        let reading = Reading::of(&rated.sha, &j, Some(&model), chrono::Utc::now());
        if !store.add_judged(&reading)? {
            eprintln!(
                "  picture {at}: its verdict was forgotten or taken back meanwhile, so nothing \
                 was kept"
            );
            continue;
        }
        kept += 1;
        eprintln!(
            "judged {at} of {}: {} clause(s), {} unanswered",
            waiting.len(),
            j.clauses.len(),
            j.unanswered
        );
    }
    Ok(())
}

/// SAM's count, of every rated picture that has a reading and no count yet
/// (`picture_judges::count`): the one judge that already gates a new
/// picture, asked here of pictures already drawn. A reading made before
/// the count could be asked this way has none, and is topped up here
/// without asking the vision model again; `again` counts them all afresh.
///
/// It is the image server's, and what it cannot do is said and never kept:
/// a server that cannot count three pictures in a row ends the counting,
/// and the table is printed from what there is. A picture with nothing to
/// read a count against is not counted, and the two reasons are tallied.
async fn count(
    home: &Path,
    store: &Store,
    rated: &[Rated],
    again: bool,
    limit: usize,
) -> Result<()> {
    use mecha_core::picture_judges::count::{counted, Skipped};
    let judged = store.judged()?;
    let waiting: Vec<(&Rated, &Reading)> = rated
        .iter()
        .filter_map(|r| Some((r, judged.readings.get(&r.sha)?)))
        .filter(|(_, reading)| again || reading.counted.is_none())
        .collect();
    if waiting.is_empty() {
        return Ok(());
    }
    let cfg = mecha_core::config::Config::load_global()?;
    let Some(image) = cfg.image.clone() else {
        eprintln!("note: no [image] server is configured, so SAM's count is not read");
        return Ok(());
    };
    // The records every process that draws shares: which model the server
    // holds, which is what keeps the next picture's memory ask whole after
    // a count (`ImageGenerate::count_people`), and what it last said of
    // segmenting, for `mecha doctor`.
    let tool = mecha_core::imagegen::ImageGenerate::new(image)?
        .with_floor(cfg.system.clone())
        .with_model_record(home.join("image").join("held-model.json"))
        .with_segment_record(mecha_core::imagegen::segment_record(home));
    let (mut made, mut no_people, mut crowd, mut failed) = (0usize, 0usize, 0usize, 0usize);
    // A pin or a scene record that did not read is said, and is neither a
    // picture with no people on record nor the image server's trouble.
    let mut unread = 0usize;
    // A reading that cannot be kept ends the counting, after SAM is given
    // back below.
    let mut unkept = None;
    for (rated, reading) in waiting {
        if made >= limit {
            break;
        }
        let bytes = match store.pinned_bytes(&rated.sha) {
            Ok(Some(bytes)) => bytes,
            // No pin: not judged either, and said there.
            Ok(None) => continue,
            Err(e) => {
                unread += 1;
                eprintln!("  not counted: the picture's pin did not read ({e:#})");
                continue;
            }
        };
        let scene = match scene_of(home, rated, &bytes) {
            Ok(scene) => scene,
            Err(e) => {
                unread += 1;
                eprintln!("  not counted: the scene record did not read ({e:#})");
                continue;
            }
        };
        match counted(&tool, &bytes, scene.as_ref()).await {
            Ok(Ok(n)) => {
                failed = 0;
                let mut reading = reading.clone();
                reading.counted = Some(n);
                match store.add_judged(&reading) {
                    Ok(true) => made += 1,
                    Ok(false) => {}
                    Err(e) => {
                        unkept = Some(e);
                        break;
                    }
                }
            }
            Ok(Err(Skipped::NoPeopleOnRecord)) => no_people += 1,
            Ok(Err(Skipped::MoreThanItsCast)) => crowd += 1,
            Err(why) => {
                failed += 1;
                if failed >= SILENT_IN_A_ROW {
                    eprintln!(
                        "note: SAM's count stopped after {SILENT_IN_A_ROW} pictures in a row it \
                         could not make ({why}); the rest are counted next time"
                    );
                    break;
                }
                eprintln!("  not counted: {why}");
            }
        }
    }
    tool.release_segmenter().await;
    if let Some(e) = unkept {
        return Err(e.context("a count could not be kept"));
    }
    eprintln!(
        "{made} picture(s) counted by SAM; not counted: {no_people} with no people on record, \
         {crowd} whose scene names more people than its cast, {unread} whose pin or record \
         did not read"
    );
    Ok(())
}

/// What came back for one picture.
#[derive(Debug, PartialEq)]
enum Heard {
    /// The judge said something of it, readable or not: a count, a yes or
    /// no, a refusal. With no question to ask, the face reader's count is
    /// what was said.
    Said,
    /// A question did not reach the judge.
    Unreached,
    /// Every question came back with no answer in it.
    Nothing,
}

fn heard(j: &Judgement) -> Heard {
    let said = |prefix: &str| j.errors.iter().any(|why| why.starts_with(prefix));
    if said(UNREACHED) {
        return Heard::Unreached;
    }
    let answered = j.people_asked.is_some() || j.clauses.iter().any(|c| c.picture.is_some());
    if !answered && said(EMPTY) {
        return Heard::Nothing;
    }
    Heard::Said
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server's trouble is never kept as the picture's reading, and the
    /// picture's own outcome always is: a refusal and an answer nobody
    /// could read are what the judge said.
    #[test]
    fn only_what_the_judge_said_is_a_reading() {
        let with = |people: Option<u32>, errors: &[&str]| Judgement {
            people_asked: people,
            errors: errors.iter().map(|e| e.to_string()).collect(),
            ..Judgement::default()
        };
        let unreached = format!("{} (connection refused)", UNREACHED);
        let empty = format!("{} (its thinking)", EMPTY);

        assert_eq!(heard(&with(Some(1), &[])), Heard::Said);
        // One question lost on the way spoils the reading, whatever else
        // was answered: the picture is asked about again.
        assert_eq!(heard(&with(Some(1), &[&unreached])), Heard::Unreached);
        assert_eq!(heard(&with(None, &[&empty, &unreached])), Heard::Unreached);
        // Nothing but empty replies is a server answering with nothing.
        assert_eq!(heard(&with(None, &[&empty, &empty])), Heard::Nothing);
        // One empty reply beside an answer is a reading, with a gap in it.
        assert_eq!(heard(&with(Some(2), &[&empty])), Heard::Said);
        // The picture's own outcomes.
        assert_eq!(heard(&with(None, &["the judge refused"])), Heard::Said);
        assert_eq!(
            heard(&with(None, &["an answer could not be read"])),
            Heard::Said
        );
        assert_eq!(
            heard(&with(None, &["the picture has no scene record"])),
            Heard::Said
        );
    }
}
