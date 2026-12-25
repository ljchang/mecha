//! Offline operations take explicit paths. Loading a key here never admits
//! the caller to the live store under .mecha.
use anyhow::{ensure, Result};
use mecha_core::memory::{
    restore_encrypted, KeyFilePolicy, Memory, RestoreAuthority, StorageAccess,
};
use std::path::{Path, PathBuf};

#[derive(clap::Args, Debug)]
pub struct Source {
    /// Acknowledge the experimental offline file format.
    #[arg(long, required = true)]
    experimental: bool,
    /// Explicit database file ending in .memory-prototype.sqlite.
    #[arg(long)]
    db: PathBuf,
    /// Owner-selected key file, outside the working and database directories.
    #[arg(long)]
    key_file: PathBuf,
    /// Additional directory all keys must be outside. Repeat for multiple roots.
    #[arg(long)]
    key_exclude_root: Vec<PathBuf>,
}

#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Generate a new private key file without opening or creating the database.
    KeyGenerate(Source),
    /// Write a NEW encrypted database snapshot. Does not back up keys, JSONL,
    /// host authority, task artifacts or provider audits.
    Backup {
        #[command(flatten)]
        source: Source,
        #[arg(long)]
        destination: PathBuf,
        #[arg(long)]
        destination_key: PathBuf,
    },
    /// Restore a NEW offline historical encrypted copy using CURRENT deletion/access
    /// authority. Newer facts/withdrawals are not merged; no live installation,
    /// source-file recovery or future cross-copy forgetting is provided.
    Restore {
        #[command(flatten)]
        source: Source,
        #[arg(long)]
        current: PathBuf,
        #[arg(long)]
        current_key: PathBuf,
        #[arg(long)]
        destination: PathBuf,
        #[arg(long)]
        destination_key: PathBuf,
    },
}

impl Source {
    fn policy(&self, others: &[&Path]) -> Result<KeyFilePolicy> {
        ensure!(self.experimental, "--experimental is required");
        let mut roots = self.key_exclude_root.clone();
        roots.push(std::env::current_dir()?.canonicalize()?);
        for db in std::iter::once(self.db.as_path()).chain(others.iter().copied()) {
            roots.push(
                db.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new("."))
                    .to_path_buf(),
            );
        }
        KeyFilePolicy::new(&roots)
    }
}

impl Command {
    pub(super) fn execute(self) -> Result<()> {
        let report = match self {
            Self::KeyGenerate(source) => {
                StorageAccess::generate_key_file(&source.key_file, &source.policy(&[])?)?;
                serde_json::json!({"key_created":true,"database_created":false})
            }
            Self::Backup {
                source,
                destination,
                destination_key,
            } => {
                let policy = source.policy(&[&destination])?;
                let storage = StorageAccess::load_key_file(&source.key_file, &policy)?;
                let target = StorageAccess::load_key_file(&destination_key, &policy)?;
                let db = Memory::open_read_only_with_storage(&source.db, storage)?;
                serde_json::to_value(db.backup_encrypted(&destination, target)?)?
            }
            Self::Restore {
                source,
                current,
                current_key,
                destination,
                destination_key,
            } => {
                let policy = source.policy(&[&current, &destination])?;
                let storage = StorageAccess::load_key_file(&source.key_file, &policy)?;
                let authority = RestoreAuthority::current(
                    &current,
                    StorageAccess::load_key_file(&current_key, &policy)?,
                );
                let target = StorageAccess::load_key_file(&destination_key, &policy)?;
                serde_json::to_value(restore_encrypted(
                    &source.db,
                    storage,
                    &destination,
                    target,
                    &authority,
                )?)?
            }
        };
        println!("{}", serde_json::to_string_pretty(&report)?);
        Ok(())
    }
}
