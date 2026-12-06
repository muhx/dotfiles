//! `rstack upgrade`: newer versions of what the repo lists. `sync` and `apply` never do this.

use anyhow::{Context, Result};
use std::fs;
use std::process::Command;

use crate::apply;
use crate::ctx::{output, prepend_path, Ctx, Os};
use crate::manifest::{applies, Manifest};
use crate::packages;

const PLUGINS: &str = "home/.zsh_plugins.txt";

pub fn run(ctx: &Ctx, no_root: bool) -> Result<()> {
    let manifest = Manifest::load(&ctx.repo)?;
    let local = ctx.home.join(".local");
    prepend_path(&[
        local.join("bin"),
        ctx.home.join(".cargo/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
    ])?;
    match ctx.os {
        Os::Macos => {
            ctx.run(Command::new("brew").arg("update"))?;
            let mut file = std::ffi::OsString::from("--file=");
            file.push(ctx.repo.join("Brewfile"));
            // `brew bundle` installs what is missing and upgrades what is listed.
            ctx.run(Command::new("brew").arg("bundle").arg(file))?;
        }
        Os::Linux if !no_root => packages::upgrade_linux(ctx)?,
        Os::Linux => {}
    }
    for tool in manifest.tools.iter().filter(|t| applies(&t.os, ctx.os)) {
        let installed = apply::tool_installed(ctx, tool);
        let script = match (&tool.upgrade, installed) {
            (Some(upgrade), true) => upgrade,
            _ => &tool.run,
        };
        if ctx.dry_run {
            println!("would upgrade tool: {}", tool.name);
            continue;
        }
        println!("upgrading {}", tool.name);
        ctx.run(Command::new("bash").args(["-euo", "pipefail", "-c", script]).current_dir(&ctx.home))
            .with_context(|| format!("could not upgrade tool: {}", tool.name))?;
    }
    plugins(ctx)
}

/// Move every `pin:` in the plugin list to the newest commit of its repo. The change is a
/// diff in this repo: review and commit it, and other machines get the same plugins.
fn plugins(ctx: &Ctx) -> Result<()> {
    let path = ctx.repo.join(PLUGINS);
    let text = fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut newest = std::collections::HashMap::new();
    let mut changed = Vec::new();
    let mut lines = Vec::new();
    for line in text.lines() {
        let Some((repo, pin)) = pinned(line) else {
            lines.push(line.to_string());
            continue;
        };
        if !newest.contains_key(repo) {
            let url = format!("https://github.com/{repo}");
            let head = output(Command::new("git").args(["ls-remote", &url, "HEAD"]))?;
            let sha = head.split_whitespace().next().unwrap_or_default().to_string();
            if sha.len() != 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                anyhow::bail!("cannot read the newest commit of {repo}");
            }
            newest.insert(repo.to_string(), sha);
        }
        let sha = &newest[repo];
        if sha != pin && !changed.contains(&repo.to_string()) {
            changed.push(repo.to_string());
        }
        lines.push(line.replace(&format!("pin:{pin}"), &format!("pin:{sha}")));
    }
    if changed.is_empty() {
        println!("zsh plugins: already newest");
        return Ok(());
    }
    if ctx.dry_run {
        println!("would move zsh plugin pins: {}", changed.join(", "));
        return Ok(());
    }
    fs::write(&path, lines.join("\n") + "\n")?;
    println!("zsh plugin pins moved ({}): review and commit {PLUGINS}", changed.join(", "));
    // The next interactive shell makes antidote check out the new commits.
    ctx.run(Command::new("zsh").args(["-ilc", "true"]))
}

/// (`owner/repo`, sha) of a plugin line that has a `pin:`.
fn pinned(line: &str) -> Option<(&str, &str)> {
    let mut words = line.split('#').next()?.split_whitespace();
    let repo = words.next()?;
    let pin = words.find_map(|w| w.strip_prefix("pin:"))?;
    let plain = |part: &str| {
        !part.is_empty() && !part.starts_with('-') && part.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    let (owner, name) = repo.split_once('/')?;
    (plain(owner) && plain(name)).then_some((repo, pin))
}

#[cfg(test)]
mod tests {
    use super::pinned;

    #[test]
    fn reads_pins_from_plugin_lines() {
        assert_eq!(pinned("a/b path:lib pin:abc  # note"), Some(("a/b", "abc")));
        assert_eq!(pinned("a/b kind:defer"), None);
        assert_eq!(pinned("# a/b pin:abc"), None);
        assert_eq!(pinned("--upload-pack=x/y pin:abc"), None);
        assert_eq!(pinned("a/b/c pin:abc"), None);
    }

    #[test]
    fn every_shipped_plugin_is_pinned() {
        for line in include_str!("../home/.zsh_plugins.txt").lines() {
            let code = line.split('#').next().unwrap().trim();
            if !code.is_empty() {
                let pin = pinned(line).unwrap_or_else(|| panic!("not pinned: {line}")).1;
                assert_eq!(pin.len(), 40, "{line}");
            }
        }
    }
}
