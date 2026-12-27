//! `mecha sites`: the web sites the owner set up on the vault's page
//! (docs/SITE-SESSIONS-DESIGN.md). Signing in is all there is to do here by
//! hand; a run reads one through `browse_site`, which signs in by itself.

use crate::GlobalOpts;
use anyhow::{bail, Result};
use mecha_core::site_signin::{sign_in, Ended};

#[derive(clap::Args, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(clap::Subcommand, Debug)]
pub enum Cmd {
    /// Have the vault sign in to a site with the password it keeps. The
    /// model is shown the labels on the sign-in page and never the password.
    SignIn {
        /// The site's name on the vault's page
        site: String,
    },
}

pub async fn run(global: &GlobalOpts, args: Args) -> Result<()> {
    let Cmd::SignIn { site } = args.cmd;
    let cfg = mecha_core::config::Config::load(&std::env::current_dir()?)?;
    let (_, provider_cfg) = cfg.provider(global.provider.as_deref())?;
    let provider = mecha_core::provider::build(provider_cfg)?;
    let model = global
        .model
        .clone()
        .or_else(|| provider_cfg.model.clone())
        .unwrap_or_else(|| provider.default_model().to_string());
    eprintln!("signing in to {site}; this can take a minute or two");
    match sign_in(&cfg, provider.as_ref(), &model, &site).await {
        Ok(Ended::SignedIn) => {
            println!("Signed in to {site}.");
            Ok(())
        }
        Ok(Ended::Owner(why)) => bail!("{site} needs you: {why}"),
        Err(why) => bail!("{why}"),
    }
}
