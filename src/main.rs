//! rstack: manage my productivity setup from this repo.

mod adopt;
mod apply;
mod ctx;
mod files;
mod machine;
mod manifest;
mod packages;
mod setup;
mod status;
mod sync;
mod upgrade;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    version,
    about = "Manage my productivity setup: packages, tools and config files",
    after_help = "\
Examples:
  rstack sync                           update this machine from the repo
  rstack status                         see what differs, changing nothing
  rstack doctor                         check security settings
  rstack upgrade                        newer packages, tools and zsh plugins
  rstack setup git                      git identity and SSH keys from GitHub
  rstack setup ssh                      SSH keys only from Bitwarden, key files deleted
  rstack add ~/.config/tmux/tmux.conf   start tracking a config file
  rstack pkg add ripgrep --to common,brew
  rstack help <command>                 options of one command"
)]
struct Cli {
    /// The dotfiles clone [default: the one rstack was built from]
    #[arg(long, global = true, env = "RSTACK_REPO", value_name = "DIR")]
    repo: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Install packages and tools, link config files and set up zsh
    Apply {
        /// Only set up config files and the git hook
        #[arg(long, conflicts_with = "no_root")]
        link_only: bool,
        /// Linux: skip system packages and the login shell change
        #[arg(long)]
        no_root: bool,
        /// Show what would change without changing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Pull the repo, then link config files and install what is missing
    Sync {
        /// Use the clone as it is, without `git pull`
        #[arg(long)]
        no_pull: bool,
        /// Only set up config files and the git hook
        #[arg(long, conflicts_with = "no_root")]
        link_only: bool,
        /// Linux: skip system packages and the login shell change
        #[arg(long)]
        no_root: bool,
        /// Show what would change without changing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Show how this machine differs from the repo (exit code 1 if it does)
    Status,
    /// Check this machine's security settings (exit code 1 if any check fails)
    Doctor,
    /// Upgrade packages, tools and zsh plugins to their newest versions
    Upgrade {
        /// Linux: skip system packages
        #[arg(long)]
        no_root: bool,
        /// Show what would change without changing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Start tracking config files from your home directory
    Add {
        /// Files in your home directory, such as ~/.config/tmux/tmux.conf
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Run the checks and show what would change
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage the package lists
    #[command(subcommand)]
    Pkg(Pkg),
    /// Set up an account on this machine
    #[command(subcommand)]
    Setup(Setup),
}

#[derive(Subcommand)]
enum Setup {
    /// Git identity, GitHub login and SSH keys, from your GitHub account
    Git {
        /// With several SSH keys: part of the name of the one to use
        #[arg(long, value_name = "NAME")]
        key: Option<String>,
        /// Show what would change without changing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Use only the Bitwarden SSH agent for SSH keys, and delete the key files in ~/.ssh
    Ssh {
        /// Also delete private keys that are not in Bitwarden, without asking
        #[arg(long)]
        yes: bool,
        /// Show what would change without changing anything
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum Pkg {
    /// Print every package list
    List,
    /// Add packages to a list (then run `rstack sync` to install them)
    Add {
        /// Package names as the package manager knows them
        #[arg(required = true)]
        names: Vec<String>,
        /// common: same name on apt and dnf. brew: the Brewfile (macOS)
        #[arg(long = "to", value_name = "LIST", required = true, value_delimiter = ',')]
        lists: Vec<packages::List>,
        /// With --to brew: a cask, not a formula
        #[arg(long)]
        cask: bool,
    },
}

fn find_repo(flag: Option<PathBuf>) -> Result<PathBuf> {
    let repo = flag.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let repo = std::path::absolute(repo)?;
    if !repo.join(manifest::FILE).is_file() || !repo.join("home").is_dir() {
        bail!(
            "{} is not a dotfiles repo. Pass --repo or set RSTACK_REPO.",
            repo.display()
        );
    }
    Ok(repo)
}

fn run(cli: Cli) -> Result<ExitCode> {
    let repo = find_repo(cli.repo)?;
    match cli.command {
        Cmd::Apply { link_only, no_root, dry_run } => {
            let ctx = ctx::Ctx::new(repo, dry_run)?;
            apply::run(&ctx, &apply::Options { link_only, no_root, missing_only: false })?;
        }
        Cmd::Sync { no_pull, link_only, no_root, dry_run } => {
            let ctx = ctx::Ctx::new(repo, dry_run)?;
            sync::run(&ctx, &sync::Options { no_pull, link_only, no_root })?;
        }
        Cmd::Status => {
            let count = status::run(&ctx::Ctx::new(repo, true)?)?;
            if count > 0 {
                println!("\n{count} difference(s). `rstack sync` fixes them.");
                return Ok(ExitCode::FAILURE);
            }
            println!("Up to date.");
        }
        Cmd::Doctor => {
            let ctx = ctx::Ctx::new(repo, true)?;
            let failed = machine::doctor(&ctx, &manifest::Manifest::load(&ctx.repo)?);
            if failed > 0 {
                println!("\n{failed} check(s) failed.");
                return Ok(ExitCode::FAILURE);
            }
            println!("\nAll checks passed.");
        }
        Cmd::Upgrade { no_root, dry_run } => upgrade::run(&ctx::Ctx::new(repo, dry_run)?, no_root)?,
        Cmd::Add { files, dry_run } => adopt::run(&ctx::Ctx::new(repo, dry_run)?, &files)?,
        Cmd::Setup(Setup::Git { key, dry_run }) => {
            setup::git(&ctx::Ctx::new(repo, dry_run)?, key.as_deref())?;
        }
        Cmd::Setup(Setup::Ssh { yes, dry_run }) => setup::ssh(&ctx::Ctx::new(repo, dry_run)?, yes)?,
        Cmd::Pkg(Pkg::List) => {
            use packages::List;
            for list in [List::Common, List::Apt, List::Dnf] {
                println!("{}: {}", list.file(), packages::read_list(&repo, list)?.join(" "));
            }
            let brew: Vec<_> = packages::read_brewfile(&repo)?.into_iter().map(|p| p.1).collect();
            println!("{}: {}", List::Brew.file(), brew.join(" "));
        }
        Cmd::Pkg(Pkg::Add { names, lists, cask }) => {
            for list in lists {
                for name in &names {
                    let verb = if packages::add(&repo, list, name, cask)? {
                        "added to"
                    } else {
                        "already in"
                    };
                    println!("{name}: {verb} {}", list.file());
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run(Cli::parse()).unwrap_or_else(|error| {
        eprintln!("error: {error:#}");
        ExitCode::from(2)
    })
}
