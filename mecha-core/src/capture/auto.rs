//! The owner's choices live outside layered config. Keep unfamiliar keys
//! through edits, but only a kind with an offer can start work.
use super::{offer, Shape};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use std::{collections::BTreeMap, fs::File, io::Write, path::Path};

#[derive(Default)]
pub struct AutoStarts(BTreeMap<String, DateTime<Utc>>);

impl AutoStarts {
    pub fn kinds() -> impl Iterator<Item = &'static str> {
        Shape::WORDS.into_iter().filter(|word| {
            serde_json::from_value((*word).into())
                .ok()
                .and_then(offer)
                .is_some()
        })
    }

    pub fn since(&self, word: &str) -> Option<DateTime<Utc>> {
        self.0
            .get(word)
            .copied()
            .filter(|_| Self::kinds().any(|k| k == word))
    }

    pub fn any_enabled(&self) -> bool {
        Self::kinds().any(|k| self.0.contains_key(k))
    }

    pub fn read(home: &Path) -> Result<Self> {
        let path = home.join("task-auto.json");
        let read = || -> Result<Self> {
            match path.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
                Err(e) => return Err(e.into()),
                Ok(m) => ensure!(m.is_file(), "expected a regular file"),
            }
            Ok(Self(serde_json::from_slice(&std::fs::read(&path)?)?))
        };
        read().with_context(|| {
            format!(
                "Cannot read {}. No tasks will start automatically.",
                path.display()
            )
        })
    }

    pub fn change(home: &Path, word: &str, on: bool) -> Result<Self> {
        ensure!(
            crate::closure::acting_actor_explained().0 == crate::closure::Actor::Owner,
            "Only the owner can change which tasks start automatically."
        );
        ensure!(
            Self::kinds().any(|k| k == word),
            "That kind of task cannot start automatically."
        );
        if !home.try_exists()? {
            crate::create_private_dir(home)?;
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(home.join("task-auto.lock"))?;
        lock.lock()?;
        let mut settings = Self::read(home)?;
        if on {
            settings.0.entry(word.into()).or_insert_with(Utc::now);
        } else {
            settings.0.remove(word);
        }
        let path = home.join("task-auto.json");
        let tmp = path.with_extension(uuid::Uuid::new_v4().to_string());
        let mut f = File::create_new(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(&settings.0)?)?;
        f.sync_all()?;
        std::fs::rename(tmp, path)?;
        File::open(home)?.sync_all()?;
        Ok(settings)
    }
}
