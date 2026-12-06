//! rstack.toml: tools, seed and copied files, macOS defaults, settings and checks.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::ctx::Os;

pub const FILE: &str = "rstack.toml";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default, rename = "tool")]
    pub tools: Vec<Tool>,
    #[serde(default, rename = "seed")]
    pub seeds: Vec<FileRule>,
    #[serde(default, rename = "copy")]
    pub copies: Vec<FileRule>,
    #[serde(default, rename = "default")]
    pub defaults: Vec<DefaultRule>,
    #[serde(default, rename = "setting")]
    pub settings: Vec<Setting>,
    #[serde(default, rename = "check")]
    pub checks: Vec<Check>,
}

/// One macOS preference, written with `defaults`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultRule {
    pub domain: String,
    pub key: String,
    /// true/false, a whole number, a decimal number or text.
    pub value: toml::Value,
    /// An app to restart so it reads the new value, such as "Finder".
    pub restart: Option<String>,
}

/// A machine setting that `check` can test and `run` can apply.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub name: String,
    #[serde(default)]
    pub os: Vec<Os>,
    pub check: String,
    pub run: String,
    /// Run as root (through sudo).
    #[serde(default)]
    pub root: bool,
}

/// Something `rstack doctor` tests and a person fixes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub name: String,
    #[serde(default)]
    pub os: Vec<Os>,
    pub run: String,
    pub hint: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    #[serde(default)]
    pub os: Vec<Os>,
    pub command: Option<String>,
    pub creates: Option<String>,
    pub run: String,
    /// What `rstack upgrade` runs for an installed tool. Without it, `run` runs again.
    pub upgrade: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRule {
    #[serde(default)]
    pub os: Vec<Os>,
    /// Path inside the repo.
    pub from: String,
    /// Destination, starting with `~/`.
    pub to: String,
}

/// An empty `os` list means every OS.
pub fn applies(list: &[Os], os: Os) -> bool {
    list.is_empty() || list.contains(&os)
}

impl Manifest {
    pub fn load(repo: &Path) -> Result<Self> {
        let path = repo.join(FILE);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("invalid {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Manifest = toml::from_str(text)?;
        let mut names = HashSet::new();
        for tool in &manifest.tools {
            if !names.insert(&tool.name) {
                bail!("tool {:?} is listed twice", tool.name);
            }
            if tool.command.is_some() == tool.creates.is_some() {
                bail!("tool {:?} needs exactly one of `command` or `creates`", tool.name);
            }
            if let Some(path) = &tool.creates {
                home_relative(path)?;
            }
        }
        // These reach `defaults` and `killall` as arguments: keep them plain words.
        let plain = |text: &str| {
            !text.is_empty()
                && !text.starts_with('-')
                && text.chars().all(|c| c.is_ascii_alphanumeric() || "._- ".contains(c))
        };
        for rule in &manifest.defaults {
            let fields = [Some(&rule.domain), Some(&rule.key), rule.restart.as_ref()];
            if let Some(bad) = fields.into_iter().flatten().find(|f| !plain(f)) {
                bail!("default {:?}: not a plain name: {bad:?}", rule.key);
            }
            if rule.value.is_table() || rule.value.is_array() || rule.value.is_datetime() {
                bail!("default {:?}: value must be true/false, a number or text", rule.key);
            }
        }
        let mut seen = HashSet::new();
        let named = manifest.settings.iter().map(|s| ("setting", &s.name));
        for (kind, name) in named.chain(manifest.checks.iter().map(|c| ("check", &c.name))) {
            if name.is_empty() || !seen.insert((kind, name)) {
                bail!("{kind} {name:?} is unnamed or listed twice");
            }
        }
        for rule in manifest.seeds.iter().chain(&manifest.copies) {
            if !is_plain_relative(Path::new(&rule.from)) {
                bail!("`from` must be a path inside the repo: {}", rule.from);
            }
            home_relative(&rule.to)?;
        }
        Ok(manifest)
    }
}

fn is_plain_relative(path: &Path) -> bool {
    path.components().next().is_some()
        && path.components().all(|c| matches!(c, Component::Normal(_)))
}

/// The part after `~/`. Rejects anything that could leave the home directory.
pub fn home_relative(path: &str) -> Result<PathBuf> {
    match path.strip_prefix("~/") {
        Some(rest) if is_plain_relative(Path::new(rest)) => Ok(PathBuf::from(rest)),
        _ => bail!("path must start with ~/ and stay inside it: {path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_manifest_is_valid() {
        let manifest = Manifest::parse(include_str!("../rstack.toml")).unwrap();
        let names: Vec<_> = manifest.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["antidote", "fzf", "starship", "zoxide", "node"]);
        assert!(!manifest.defaults.is_empty() && !manifest.settings.is_empty());
        assert!(manifest.checks.len() >= 4);
    }

    #[test]
    fn rejects_mistakes() {
        for bad in [
            "[[tool]]\nname='a'\nrun='x'",
            "[[tool]]\nname='a'\nrun='x'\ncommand='a'\ncreates='~/a'",
            "[[tool]]\nname='a'\nrun='x'\ncommand='a'\n[[tool]]\nname='a'\nrun='x'\ncommand='a'",
            "[[tool]]\nname='a'\nrun='x'\ncommand='a'\nos=['windows']",
            "[[tool]]\nname='a'\nrun='x'\ncommand='a'\ntypo=1",
            "[[seed]]\nfrom='../x'\nto='~/x'",
            "[[seed]]\nfrom='x'\nto='/etc/x'",
            "[[copy]]\nfrom='x'\nto='~/../x'",
            "[[tools]]\nname='a'",
            "[[default]]\ndomain='x'\nkey='-g'\nvalue=1",
            "[[default]]\ndomain='x'\nkey='k'\nvalue=[1]",
            "[[default]]\ndomain='x'\nkey='k'\nvalue=1\nrestart='a;b'",
            "[[setting]]\nname='a'\ncheck='x'",
            "[[setting]]\nname='a'\ncheck='x'\nrun='y'\n[[setting]]\nname='a'\ncheck='x'\nrun='y'",
            "[[check]]\nname='a'\nrun='x'",
        ] {
            assert!(Manifest::parse(bad).is_err(), "accepted: {bad}");
        }
    }
}
