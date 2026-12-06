//! `rstack sync`: pull the repo, then link config files and install what is missing.

use anyhow::{Context, Result};
use std::os::unix::process::CommandExt;
use std::process::Command;

use crate::apply;
use crate::ctx::{output, prepend_path, succeeds, Ctx};

/// A change to any of these means the running rstack is older than the repo.
const OWN_CODE: [&str; 3] = ["src", "Cargo.toml", "Cargo.lock"];

pub struct Options {
    pub no_pull: bool,
    pub link_only: bool,
    pub no_root: bool,
}

pub fn run(ctx: &Ctx, options: &Options) -> Result<()> {
    if !options.no_pull && ctx.repo.join(".git").exists() {
        let before = head(ctx)?;
        ctx.run(git(ctx).args(["pull", "--ff-only"]))
            .context("could not update the repo; fix that, or pass --no-pull")?;
        let after = head(ctx)?;
        let mut diff = git(ctx);
        diff.args(["diff", "--quiet", &before, &after, "--"]).args(OWN_CODE);
        if before != after && !succeeds(&mut diff) {
            return rebuild_and_restart(ctx, options);
        }
    }
    apply::run(
        ctx,
        &apply::Options {
            link_only: options.link_only,
            no_root: options.no_root,
            missing_only: true,
        },
    )
}

fn git(ctx: &Ctx) -> Command {
    let mut git = Command::new("git");
    git.arg("-C").arg(&ctx.repo);
    git
}

fn head(ctx: &Ctx) -> Result<String> {
    Ok(output(git(ctx).args(["rev-parse", "HEAD"]))?.trim().to_string())
}

/// The pull changed rstack itself: build the new one and let it do the rest.
fn rebuild_and_restart(ctx: &Ctx, options: &Options) -> Result<()> {
    println!("rstack changed: rebuilding");
    let local = ctx.home.join(".local");
    prepend_path(&[
        local.join("bin"),
        ctx.home.join(".cargo/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ])?;
    apply::ensure_cargo(ctx)?;
    ctx.run(
        Command::new("cargo")
            .args(["install", "--quiet", "--locked", "--force", "--path"])
            .arg(&ctx.repo)
            .arg("--root")
            .arg(&local),
    )?;
    let mut new = Command::new(local.join("bin/rstack"));
    new.arg("--repo").arg(&ctx.repo).args(["sync", "--no-pull"]);
    if options.link_only {
        new.arg("--link-only");
    }
    if options.no_root {
        new.arg("--no-root");
    }
    Err(new.exec()).context("cannot start the rebuilt rstack")
}
