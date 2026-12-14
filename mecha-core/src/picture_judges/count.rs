//! SAM's count of a picture's people, as a judge of a picture already
//! drawn ([`super::Judge::PeopleCounted`]).
//!
//! The count is `imagegen`'s instrument: one segmentation for "person",
//! one mask a find (`ImageGenerate::count_people`). Inside a draw it
//! decides what the job draws next, and stays there. Here it is asked of
//! an old picture, which is what lets calibration set the one judge that
//! already gates beside the owner's verdicts, where before its figures
//! were measured by hand.
//!
//! **What is not counted is said, and is not a pass.** A picture with no
//! scene, or one that does not know its people, has nothing to read a
//! count against. A scene whose words name more people than its cast (a
//! crowd in the setting, one `who` that is several) is over its cast by
//! design, and a draw does not count it either. Both are a [`Skipped`]. An
//! image server that could not count is the outer `Err`, with its reason:
//! the server's trouble, which a caller that keeps readings must not keep
//! as the picture's.

use crate::imagegen::ImageGenerate;
use crate::scene::Scene;

/// Why a picture was not counted, where the picture and not the server is
/// the reason. Closed, so a caller can count them without words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skipped {
    /// No scene record, or one that does not know its people.
    NoPeopleOnRecord,
    /// The scene's words name more people than its cast lists.
    MoreThanItsCast,
}

/// Whether `scene` gives a count something to be read against, or why not.
pub fn countable(scene: Option<&Scene>) -> Result<(), Skipped> {
    let Some(scene) = scene.filter(|s| s.people_known) else {
        return Err(Skipped::NoPeopleOnRecord);
    };
    if ImageGenerate::names_more_than_its_cast(scene) {
        return Err(Skipped::MoreThanItsCast);
    }
    Ok(())
}

/// SAM's count of the people in `picture`, for a picture whose `scene`
/// gives it something to be read against ([`countable`]): `Ok(Err(_))` is
/// a picture not counted and why, and the outer `Err` an image server that
/// could not count, as a sentence.
pub async fn counted(
    tool: &ImageGenerate,
    picture: &[u8],
    scene: Option<&Scene>,
) -> Result<Result<u32, Skipped>, String> {
    if let Err(why) = countable(scene) {
        return Ok(Err(why));
    }
    let n = tool.count_people(picture).await?;
    Ok(Ok(u32::try_from(n).unwrap_or(u32::MAX)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Field, Origin, Person, Setting, Who};

    fn one_person(setting: &str) -> Scene {
        Scene {
            setting: Some(Field {
                value: Setting::Words {
                    text: setting.into(),
                },
                origin: Origin::Clean,
            }),
            people: vec![Person {
                who: Who::Described("a gardener in a straw hat".into()),
                at: None,
                wearing: String::new(),
                doing: String::new(),
                expression: String::new(),
                origin: Origin::Clean,
            }],
            people_known: true,
            ..Scene::default()
        }
    }

    /// A count needs a cast to be read against, and a scene that names a
    /// crowd has none it could be over: each is its own reason, and
    /// neither reaches the image server.
    #[test]
    fn a_picture_with_nothing_to_read_against_is_not_counted() {
        assert_eq!(countable(None), Err(Skipped::NoPeopleOnRecord));
        let mut unknown = one_person("a greenhouse");
        unknown.people_known = false;
        assert_eq!(countable(Some(&unknown)), Err(Skipped::NoPeopleOnRecord));
        assert_eq!(
            countable(Some(&one_person("a market square full of shoppers"))),
            Err(Skipped::MoreThanItsCast)
        );
        assert_eq!(countable(Some(&one_person("a greenhouse"))), Ok(()));
    }
}
