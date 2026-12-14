//! The picture judges: everything that reads a drawn picture against what
//! was asked for and gives a verdict, in one place.
//!
//! They were written for persona replays and lived under `persona`; since
//! the owner's verdicts are calibrated against them (`imagelearn`), and
//! the reference bank and the nightly loop are to call them too, they are
//! here, where every feature that judges a picture finds the same ones
//! (owner, 2026-12-14: "worried about them getting lost and duplicated
//! and scattered").
//!
//! **Judges call instruments, and no instrument knows a threshold or an
//! expectation.** An instrument says what is in a picture: the face
//! detector (`face`), ArcFace (`face_id`), the camera read (`camera`),
//! layout similarity and SAM's masks (`imagegen`). Each is used to draw
//! pictures too, so they stay where they are. A judge sets an instrument's
//! answer beside the scene's record and says whether the picture is at
//! fault. What that leaves here:
//!
//! - [`battery`]: the questions, their parsing, the identity judge, and
//!   the judgement of one picture with its words.
//! - [`ask`]: how the questions reach a model, as quarantined one-shots.
//!   The caller brings the provider, and with it the hold on the model.
//! - [`count`]: SAM's count of people, asked of a picture already drawn.
//! - [`reading`]: a judgement kept as counts and closed names, and the
//!   closed list of judges read off it ([`Judge`]).
//! - [`threshold`]: every line that turns a face's similarity into a
//!   verdict.
//!
//! The rules a judge keeps:
//!
//! - **Could not say is never a pass.** A judge answers `Some(true)` for a
//!   fault, `Some(false)` for none, and `None` when it had nothing to read
//!   against or no answer ([`Judge::flags`]). What a judge needs may be
//!   absent on a machine, the detector's weights or a vision model, and
//!   that is `None` with the reason said, never a silent pass.
//! - **No judge checks a feature switch.** A judge is a function of a
//!   picture and its record. Whether it may run is the caller's door
//!   (`mecha imagelearn calibrate` refuses with image learning off), so
//!   one judge serves features that are switched on and off apart.
//! - **The list is closed, and calibration walks it.** Nothing gates a
//!   picture on a judge the calibration table has not measured
//!   (`docs/IMAGE-LEARNING-DESIGN.md` IL16).
//!
//! One judge also runs inside a draw, where it decides what the job draws
//! next, and that half is `imagegen`'s: the count of people after a render
//! (`ARCHITECTURE.md` §Image generation, "counted after it is drawn"). It
//! is on the list all the same ([`Judge::PeopleCounted`]), asked of a
//! picture already drawn through [`count`], so calibration reads it beside
//! the others. A re-shoot's second pass is kept or not by its face, inside
//! the draw too; its threshold is here with the others, and the layout
//! lines a draw reads (`imagegen::NEAR_COPY_LAYOUT`, `PAINT_UNCHANGED`,
//! `PAINT_BARELY`) stay beside the draw they steer.

pub mod ask;
pub mod battery;
pub mod count;
pub mod reading;
pub mod threshold;

pub use reading::{Answer, Judge, Reading, BATTERY};
