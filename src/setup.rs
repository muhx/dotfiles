//! `rstack setup git`: take the git identity and SSH keys from the GitHub account `gh` is
//! logged in to. Identity and signing settings go in ~/.gitconfig.local, never in the repo.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::ctx::{output, succeeds, which, Ctx};

const HOST: &str = "github.com";
/// What `gh` needs to list and add both kinds of key.
const SCOPES: &str = "admin:public_key,admin:ssh_signing_key";

/// A public key as GitHub compares it (`type base64`), plus where it came from.
#[derive(Debug, PartialEq, Eq)]
struct Key {
    public: String,
    comment: String,
    /// Set when the key was read from a file and not from the SSH agent.
    file: Option<PathBuf>,
}

pub fn git(ctx: &Ctx, wanted: Option<&str>) -> Result<()> {
    for command in ["git", "gh"] {
        if which(command).is_none() {
            bail!("{command} is not installed; run `rstack sync` first");
        }
    }
    if !succeeds(Command::new("gh").args(["auth", "status", "--hostname", HOST])) {
        ctx.run(Command::new("gh").args(["auth", "login", "--hostname", HOST, "--scopes", SCOPES]))?;
        if ctx.dry_run {
            println!("Dry run: log in to see the rest.");
            return Ok(());
        }
    }

    // Identity: the GitHub username, and an email GitHub ties to the account.
    let account = output(Command::new("gh").args([
        "api",
        "user",
        "--jq",
        r#".login, .id, (.email // "")"#,
    ]))?;
    let mut fields = account.lines();
    let (login, id, public_email) = (
        fields.next().unwrap_or_default().trim(),
        fields.next().unwrap_or_default().trim(),
        fields.next().unwrap_or_default().trim(),
    );
    if login.is_empty() || id.is_empty() {
        bail!("could not read the GitHub account");
    }
    println!("GitHub account: {login}");
    let local = ctx.home.join(".gitconfig.local");
    set(ctx, &local, "user.name", login)?;
    match effective(ctx, "user.email") {
        Some(email) => println!("user.email: kept {email}"),
        None if !public_email.is_empty() => set(ctx, &local, "user.email", public_email)?,
        // GitHub's private address always counts as a verified email of the account.
        None => set(ctx, &local, "user.email", &format!("{id}+{login}@users.noreply.{HOST}"))?,
    }

    let agent = Command::new("ssh-add").arg("-L").stderr(Stdio::null()).output();
    let agent = agent.map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
    let fallback = ctx.home.join(".ssh/id_ed25519.pub");
    let Some(key) = pick_key(&agent, &fallback, wanted)? else {
        println!(
            "No SSH key: none in the SSH agent and no {}. Identity is set; keys are not.",
            fallback.display()
        );
        return Ok(());
    };
    let source = match &key.file {
        Some(file) => file.display().to_string(),
        None => "the SSH agent".into(),
    };
    println!("SSH key: {} from {source}", key.comment);

    // Signing keys need a scope that `gh auth login` does not ask for by default.
    if registered("user/ssh_signing_keys").is_none() {
        ctx.run(Command::new("gh").args(["auth", "refresh", "--hostname", HOST, "--scopes", SCOPES]))?;
    }
    for (kind, endpoint) in [("authentication", "user/keys"), ("signing", "user/ssh_signing_keys")] {
        match registered(endpoint) {
            Some(keys) if keys.contains(&key.public) => println!("{kind} key: already on GitHub"),
            None if !ctx.dry_run => bail!("cannot list {kind} keys on GitHub"),
            _ => {
                ctx.run(Command::new("gh").args([
                    "api",
                    "--silent",
                    endpoint,
                    "-f",
                    &format!("title={}", key.comment),
                    "-f",
                    &format!("key={}", key.public),
                ]))?;
                if !ctx.dry_run {
                    println!("{kind} key: added to GitHub");
                }
            }
        }
    }

    // A key in the agent is named by its text, so no key file has to exist on this machine.
    let signing_key = match &key.file {
        Some(file) => file.display().to_string(),
        None => format!("key::{}", key.public),
    };
    set(ctx, &local, "gpg.format", "ssh")?;
    set(ctx, &local, "user.signingkey", &signing_key)?;
    set(ctx, &local, "commit.gpgsign", "true")?;
    set(ctx, &local, "tag.gpgsign", "true")?;
    // Lets git verify your own signatures (`git log --show-signature`).
    if let Some(email) = effective(ctx, "user.email").filter(|_| !ctx.dry_run) {
        let signers = ctx.home.join(".config/git/allowed_signers");
        let mut text = std::fs::read_to_string(&signers).unwrap_or_default();
        if !text.contains(&key.public) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("{email} namespaces=\"git\" {}\n", key.public));
            ctx.write(&signers, text.as_bytes(), 0o644)?;
        }
        set(ctx, &local, "gpg.ssh.allowedSignersFile", "~/.config/git/allowed_signers")?;
    }
    if ctx.dry_run {
        println!("\nDry run: nothing was changed.");
    }
    Ok(())
}

/// The keys of one kind on the account, or None when `gh` may not list them.
fn registered(endpoint: &str) -> Option<Vec<String>> {
    let out = Command::new("gh")
        .args(["api", endpoint, "--paginate", "--jq", ".[].key"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| parse_key(line, None))
            .map(|key| key.public)
            .collect()
    })
}

/// `type base64 [comment]`, as `ssh-add -L` and .pub files have it.
fn parse_key(line: &str, file: Option<&Path>) -> Option<Key> {
    let mut words = line.split_whitespace();
    let (kind, data) = (words.next()?, words.next()?);
    if !["ssh-", "ecdsa-", "sk-"].iter().any(|prefix| kind.starts_with(prefix)) {
        return None;
    }
    let comment = words.collect::<Vec<_>>().join(" ");
    Some(Key {
        public: format!("{kind} {data}"),
        comment: if comment.is_empty() { "rstack".into() } else { comment },
        file: file.map(Path::to_path_buf),
    })
}

/// The agent's key (such as Bitwarden's), or else the usual key file. With several keys in
/// the agent, `wanted` picks one by a part of its comment or text.
fn pick_key(agent: &str, fallback: &Path, wanted: Option<&str>) -> Result<Option<Key>> {
    let mut keys: Vec<Key> = agent.lines().filter_map(|line| parse_key(line, None)).collect();
    if let Ok(text) = std::fs::read_to_string(fallback) {
        if let Some(key) = parse_key(&text, Some(fallback)) {
            // The same key in the agent wins: it needs no file.
            if !keys.iter().any(|k| k.public == key.public) && (keys.is_empty() || wanted.is_some()) {
                keys.push(key);
            }
        }
    }
    if let Some(wanted) = wanted {
        keys.retain(|k| {
            k.comment.contains(wanted)
                || k.public.contains(wanted)
                || k.file.as_ref().is_some_and(|f| f.to_string_lossy().contains(wanted))
        });
        if keys.is_empty() {
            bail!("no SSH key matches --key {wanted:?}");
        }
    }
    if keys.len() > 1 {
        let names: Vec<_> = keys.iter().map(|k| k.comment.as_str()).collect();
        bail!("several SSH keys: {}. Pick one with --key <name>.", names.join(", "));
    }
    Ok(keys.pop())
}

/// The value git uses for every repo, from ~/.gitconfig and what it includes.
fn effective(ctx: &Ctx, key: &str) -> Option<String> {
    let global = ctx.home.join(".gitconfig");
    let out = Command::new("git")
        .args(["config", "--includes", "-f"])
        .arg(global)
        .args(["--get", key])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !value.is_empty()).then_some(value)
}

/// Set a value in ~/.gitconfig.local. ~/.gitconfig is read after it, so the same setting
/// there would win: remove it, to keep one place for each setting.
fn set(ctx: &Ctx, local: &Path, key: &str, value: &str) -> Result<()> {
    let config = |file: &Path| {
        let mut git = Command::new("git");
        git.arg("config").arg("-f").arg(file);
        git
    };
    let current = Command::new("git")
        .arg("config")
        .arg("-f")
        .arg(local)
        .args(["--get", key])
        .stderr(Stdio::null())
        .output()
        .context("cannot run git")?;
    if String::from_utf8_lossy(&current.stdout).trim() != value {
        ctx.run(config(local).args([key, value]))?;
        if !ctx.dry_run {
            println!("{key}: set to {value}");
        }
    }
    let global = ctx.home.join(".gitconfig");
    if succeeds(config(&global).args(["--get", key])) {
        ctx.run(config(&global).args(["--unset-all", key]))?;
        if !ctx.dry_run {
            println!("{key}: removed from ~/.gitconfig (now in ~/.gitconfig.local)");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "ssh-ed25519 AAAAaaaa";
    const B: &str = "ssh-ed25519 AAAAbbbb";

    #[test]
    fn picks_the_agent_key_then_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("id_ed25519.pub");
        let none = dir.path().join("none.pub");
        assert_eq!(pick_key("", &none, None).unwrap(), None);
        assert_eq!(pick_key("The agent has no identities.\n", &none, None).unwrap(), None);

        std::fs::write(&file, format!("{B} me-at-laptop\n")).unwrap();
        let from_file = pick_key("", &file, None).unwrap().unwrap();
        assert_eq!((from_file.public.as_str(), from_file.file.as_deref()), (B, Some(file.as_path())));

        // A key in the agent wins over the file, and an untitled key still gets a title.
        let from_agent = pick_key(&format!("{A}\n"), &file, None).unwrap().unwrap();
        assert_eq!(from_agent, Key { public: A.into(), comment: "rstack".into(), file: None });

        let two = format!("{A} Personal\n{B} Work key\n");
        assert!(pick_key(&two, &none, None).is_err());
        assert_eq!(pick_key(&two, &none, Some("Work")).unwrap().unwrap().public, B);
        assert!(pick_key(&two, &none, Some("nope")).is_err());
        // --key can also reach the file when the agent has other keys.
        let by_path = pick_key(&format!("{A} Personal\n"), &file, Some("id_ed25519")).unwrap().unwrap();
        assert_eq!(by_path.file.as_deref(), Some(file.as_path()));
    }
}
