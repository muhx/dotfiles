//! Machine state from rstack.toml: macOS defaults, settings and the `rstack doctor` checks.

use anyhow::{bail, Result};
use std::process::{Command, Stdio};

use crate::ctx::{succeeds, Ctx, Os};
use crate::manifest::{applies, DefaultRule, Manifest, Setting};

fn bash(script: &str) -> Command {
    let mut bash = Command::new("bash");
    bash.args(["-euo", "pipefail", "-c", script]);
    bash
}

/// The `defaults write` type flag and value text.
fn typed(value: &toml::Value) -> (&'static str, String) {
    match value {
        toml::Value::Boolean(b) => ("-bool", b.to_string()),
        toml::Value::Integer(n) => ("-int", n.to_string()),
        toml::Value::Float(f) => ("-float", f.to_string()),
        other => ("-string", other.as_str().unwrap_or_default().to_string()),
    }
}

/// Whether what `defaults read` printed is the wanted value.
fn same(value: &toml::Value, read: &str) -> bool {
    let read = read.trim();
    match value {
        toml::Value::Boolean(b) => read == if *b { "1" } else { "0" },
        toml::Value::Float(f) => read.parse::<f64>().is_ok_and(|r| r == *f),
        other => read == typed(other).1,
    }
}

fn default_set(rule: &DefaultRule) -> bool {
    Command::new("defaults")
        .args(["read", &rule.domain, &rule.key])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && same(&rule.value, &String::from_utf8_lossy(&out.stdout)))
}

fn setting_applied(setting: &Setting) -> bool {
    succeeds(&mut bash(&setting.check))
}

/// What differs, for `rstack status`.
pub fn differences(ctx: &Ctx, manifest: &Manifest) -> Vec<String> {
    let mut found = Vec::new();
    if ctx.os == Os::Macos {
        for rule in manifest.defaults.iter().filter(|r| !default_set(r)) {
            found.push(format!("macOS default not set: {} {}", rule.domain, rule.key));
        }
    }
    for setting in manifest.settings.iter().filter(|s| applies(&s.os, ctx.os)) {
        if !setting_applied(setting) {
            found.push(format!("setting not applied: {}", setting.name));
        }
    }
    found
}

/// Write the defaults and apply the settings that are not in place. A setting that fails
/// (a cancelled password prompt, say) does not stop the others.
pub fn apply(ctx: &Ctx, manifest: &Manifest, no_root: bool) -> Result<()> {
    if ctx.os == Os::Macos {
        let mut restart = Vec::new();
        for rule in manifest.defaults.iter().filter(|r| !default_set(r)) {
            let (flag, value) = typed(&rule.value);
            ctx.run(Command::new("defaults").args(["write", &rule.domain, &rule.key, flag, &value]))?;
            if let Some(app) = &rule.restart {
                if !restart.contains(app) {
                    restart.push(app.clone());
                }
            }
        }
        for app in restart {
            if ctx.dry_run {
                println!("would restart {app}");
            } else {
                succeeds(Command::new("killall").arg(&app));
            }
        }
    }
    let mut failed = Vec::new();
    for setting in manifest.settings.iter().filter(|s| applies(&s.os, ctx.os)) {
        if (setting.root && no_root) || setting_applied(setting) {
            continue;
        }
        if ctx.dry_run {
            println!("would apply setting: {}", setting.name);
            continue;
        }
        println!("applying setting: {}", setting.name);
        let mut command = if setting.root {
            let argv = ["bash", "-euo", "pipefail", "-c", &setting.run].map(String::from);
            ctx.root_command(&argv)?
        } else {
            bash(&setting.run)
        };
        if ctx.run(&mut command).is_err() || !setting_applied(setting) {
            failed.push(setting.name.as_str());
        }
    }
    if !failed.is_empty() {
        bail!("could not apply: {}. Run `rstack sync` in a terminal to retry.", failed.join(", "));
    }
    Ok(())
}

/// `rstack doctor`: run every check, print the result and return how many failed.
pub fn doctor(ctx: &Ctx, manifest: &Manifest) -> usize {
    let mut failed = 0;
    for check in manifest.checks.iter().filter(|c| applies(&c.os, ctx.os)) {
        let out = bash(&check.run).current_dir(&ctx.home).stdin(Stdio::null()).output();
        if out.as_ref().is_ok_and(|o| o.status.success()) {
            println!("ok    {}", check.name);
            continue;
        }
        failed += 1;
        println!("FAIL  {}", check.name);
        if let Ok(out) = out {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                println!("        {line}");
            }
        }
        println!("      fix: {}", check.hint);
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_apply_once_and_one_failure_does_not_stop_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name).display().to_string();
        let manifest = Manifest::parse(&format!(
            "[[setting]]\nname='broken'\ncheck='test -e {missing}'\nrun='true'\n\
             [[setting]]\nname='works'\ncheck='test -e {marker}'\nrun='echo x >> {marker}'\n\
             [[setting]]\nname='root'\nroot=true\ncheck='false'\nrun='false'\n",
            missing = at("missing"),
            marker = at("marker"),
        ))
        .unwrap();
        let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let dry = Ctx::new(repo.clone(), true).unwrap();
        apply(&dry, &manifest, true).unwrap();
        assert!(!dir.path().join("marker").exists(), "dry run applied a setting");

        let ctx = Ctx::new(repo, false).unwrap();
        let error = apply(&ctx, &manifest, true).unwrap_err().to_string();
        assert!(error.contains("broken") && !error.contains("works"), "{error}");
        assert!(apply(&ctx, &manifest, true).is_err());
        assert_eq!(std::fs::read_to_string(dir.path().join("marker")).unwrap(), "x\n");
    }

    #[test]
    fn default_values_compare_as_defaults_prints_them() {
        let value = |text: &str| -> toml::Value {
            toml::from_str::<toml::Table>(&format!("v = {text}")).unwrap().remove("v").unwrap()
        };
        assert!(same(&value("true"), "1\n") && !same(&value("true"), "0\n"));
        assert!(same(&value("false"), "0") && !same(&value("false"), "false"));
        assert!(same(&value("15"), "15\n") && !same(&value("15"), "2"));
        assert!(same(&value("0.5"), "0.5") && same(&value("0.5"), "0.50"));
        assert!(same(&value("'Nlsv'"), "Nlsv\n") && !same(&value("'Nlsv'"), "icnv"));
        assert_eq!(typed(&value("true")), ("-bool", "true".to_string()));
        assert_eq!(typed(&value("2")), ("-int", "2".to_string()));
        assert_eq!(typed(&value("'a b'")), ("-string", "a b".to_string()));
    }
}
