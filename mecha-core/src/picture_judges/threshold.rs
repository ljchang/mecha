//! Where a face's similarity becomes a verdict: every face-match
//! threshold, each named for the question it answers.
//!
//! All three are ArcFace cosine similarities (`face_id::similarity`), and
//! they differ because the questions do. The same face scores lower the
//! more the two pictures differ, so "is this the same person" has one
//! answer across two pictures of a scene and another across two passes of
//! one frame. A new face-match threshold goes here with what it was
//! measured on, and never beside the code that reads it. The layout lines
//! a draw reads are not faces' and stay in `imagegen`.

/// **The same person as a library portrait, in a different picture.** The
/// similarity at which a face in a drawn picture is taken for a library
/// character's: the line under which two different people's faces fall
/// (0.35 at most on py-feat's own measure). Read by the identity judge
/// ([`super::Judge::Identity`]).
///
/// Measured 2026-12-14 on the pictures the owner rated: 68 of 81 pairs of
/// a picture with its own character pass, and none of 955 pairs with
/// another character (`docs/IMAGE-LEARNING-DESIGN.md` §6.2).
pub const IDENTITY_MATCH: f32 = 0.35;

/// **The same face across two passes of one frame.** The least a re-shoot's
/// second pass may be like its first and be kept (`imagegen`'s
/// `detail_verdict`). The two passes are one frame, so a kept face scores
/// high: 0.72 to 0.96 over 28 pairs that the eye called the same person
/// (2026-11-13), where two different people score under 0.3 and one person
/// at two angles about 0.5.
pub const DETAIL_ALIKE: f32 = 0.6;

/// **The same face after a portrait is redrawn larger.** A redraw closer
/// to its portrait than this is the same face (`mecha imagelib upscale`).
/// Two redraws of one 401 px portrait scored 0.95 and 0.947 against it,
/// and ArcFace puts two different people well under 0.5.
pub const SAME_FACE: f32 = 0.8;

#[cfg(test)]
mod tests {
    use super::*;

    /// The looser the question, the lower its line: a face that passes as
    /// the same after a redraw passes as the same across two passes, and
    /// one that passes there passes as the same person. A threshold added
    /// out of that order is answering a different question.
    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn the_thresholds_are_ordered_by_how_alike_the_pictures_are() {
        assert!(IDENTITY_MATCH < DETAIL_ALIKE);
        assert!(DETAIL_ALIKE < SAME_FACE);
    }
}
