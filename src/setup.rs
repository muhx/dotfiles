//! `rstack setup git`: take the git identity and SSH keys from the GitHub account `gh` is
//! logged in to. Identity and signing settings go in ~/.gitconfig.local, never in the repo.
//! `rstack setup ssh`: make the Bitwarden SSH agent the only source of SSH keys.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::os::unix::fs::FileTypeExt;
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

    let sockets = bitwarden_sockets(ctx);
    let agent = agent_keys(&sockets);
    let fallback = ctx.home.join(".ssh/id_ed25519.pub");
    let Some(key) = pick_key(&agent, &fallback, wanted)? else {
        println!(
            "No SSH key: none in the SSH agent and no {}. Identity is set; keys are not.",
            fallback.display()
        );
        if let Some(hint) = bitwarden_hint(bitwarden_installed(ctx), !sockets.is_empty()) {
            println!("{hint}");
        }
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

/// Where the Bitwarden desktop app puts its agent socket. The second is the Mac App Store
/// build. The same two paths are in home/.zshenv.
const SOCKETS: &[&str] = &[
    "~/.bitwarden-ssh-agent.sock",
    "~/Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock",
];
const BLOCK_START: &str = "# >>> rstack setup ssh >>>";
const BLOCK_END: &str = "# <<< rstack setup ssh <<<";

pub fn ssh(ctx: &Ctx, yes: bool) -> Result<()> {
    let is_socket = |path: &Path| std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket());
    let Some(socket) = SOCKETS.iter().find(|s| is_socket(&ctx.expand(s))) else {
        bail!(
            "the Bitwarden SSH agent is not running: no socket at {}. In the Bitwarden desktop \
             app, turn on Settings > Enable SSH agent. Nothing was changed.",
            SOCKETS.join(" or ")
        );
    };
    // Nothing is deleted unless the agent answers with a key, so a key always remains.
    let listed = Command::new("ssh-add")
        .arg("-L")
        .env("SSH_AUTH_SOCK", ctx.expand(socket))
        .stderr(Stdio::null())
        .output()
        .context("cannot run ssh-add")?;
    let vault: Vec<Key> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| parse_key(line, None))
        .collect();
    if vault.is_empty() {
        bail!(
            "the Bitwarden SSH agent at {socket} has no keys. Unlock the vault and add your \
             key as an \"SSH key\" item. Nothing was changed."
        );
    }
    let names: Vec<_> = vault.iter().map(|k| k.comment.as_str()).collect();
    println!("Bitwarden SSH agent: {}", names.join(", "));
    let in_vault = |key: &Option<Key>| key.as_ref().is_some_and(|k| vault.iter().any(|v| v.public == k.public));

    // ~/.ssh/config: ssh takes the agent from here, also in apps that zsh did not start.
    let config = ctx.home.join(".ssh/config");
    let old = std::fs::read_to_string(&config).unwrap_or_default();
    let new = with_block(&old, socket);
    if new == old {
        println!("{}: already uses only the Bitwarden agent", config.display());
    } else {
        ctx.write(&config, new.as_bytes(), 0o600)?;
        if !ctx.dry_run {
            println!("{}: keys come only from the Bitwarden agent", config.display());
        }
    }
    for (number, line) in without_block(&new).lines().enumerate() {
        let mut words = line.split(|c: char| c.is_whitespace() || c == '=').filter(|w| !w.is_empty());
        if words.next().is_some_and(|w| w.eq_ignore_ascii_case("IdentityFile")) {
            println!("note: your part of {} still names a key file (line {}): {}", config.display(), number + 1, line.trim());
        }
    }

    // Key files in ~/.ssh. A key that is not in the vault is gone for good once deleted.
    let mut delete: Vec<PathBuf> = Vec::new();
    let mut kept = 0;
    let mut files: Vec<PathBuf> = std::fs::read_dir(ctx.home.join(".ssh"))
        .map(|dir| dir.filter_map(|entry| Some(entry.ok()?.path())).collect())
        .unwrap_or_default();
    files.sort();
    let is_file = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    let add = |path: PathBuf, delete: &mut Vec<PathBuf>| {
        if is_file(&path) && !delete.contains(&path) {
            delete.push(path);
        }
    };
    for file in files.iter().filter(|f| is_file(f)) {
        let text = String::from_utf8_lossy(&std::fs::read(file).unwrap_or_default()).into_owned();
        let name = file.to_string_lossy();
        if text.contains("PRIVATE KEY-----") {
            let public = PathBuf::from(format!("{name}.pub"));
            // The key's own text when it has no passphrase, or else the file next to it.
            let derived = Command::new("ssh-keygen").args(["-y", "-P", "", "-f"]).arg(file).stderr(Stdio::null()).output();
            let key = derived
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| parse_key(&String::from_utf8_lossy(&out.stdout), None))
                .or_else(|| parse_key(&std::fs::read_to_string(&public).ok()?, None));
            if in_vault(&key) {
                println!("{name}: private key, also in Bitwarden");
            } else if !yes && !confirm(ctx, &format!("{name}: private key that is NOT in Bitwarden. Delete it for good?"))? {
                println!("{name}: kept");
                kept += 1;
                continue;
            }
            add(file.clone(), &mut delete);
            add(public, &mut delete);
            add(PathBuf::from(format!("{name}-cert.pub")), &mut delete);
        } else if name.ends_with(".pub") && !name.ends_with("-cert.pub") {
            // A public key is kept when Bitwarden has its private key: git and ssh can
            // name the key by this file. Next to a kept private key it stays too.
            let private = PathBuf::from(name.trim_end_matches(".pub"));
            let key = parse_key(&text, None);
            if key.is_some() && !in_vault(&key) && !is_file(&private) {
                add(file.clone(), &mut delete);
            }
        }
    }
    for file in &delete {
        if ctx.dry_run {
            println!("would delete {}", file.display());
        } else {
            std::fs::remove_file(file).with_context(|| format!("cannot delete {}", file.display()))?;
            println!("deleted {}", file.display());
        }
    }
    if delete.is_empty() && kept == 0 {
        println!("No other SSH keys in {}", ctx.home.join(".ssh").display());
    }

    // Git may sign with a key file that is now gone.
    if let Some(signing) = effective(ctx, "user.signingkey").filter(|s| !s.starts_with("key::")) {
        let file = ctx.expand(&signing);
        if delete.contains(&file) || !file.exists() {
            println!("git signs with {signing}, which is gone. Run: rstack setup git");
        }
    }
    if kept > 0 {
        println!("{kept} private key(s) kept. ssh no longer offers them; move them into Bitwarden, then run this again.");
    }
    if ctx.dry_run {
        println!("\nDry run: nothing was changed.");
    }
    Ok(())
}

/// Ask on the terminal. No answer (or a dry run) counts as no.
fn confirm(ctx: &Ctx, question: &str) -> Result<bool> {
    if ctx.dry_run {
        println!("{question} (asked when not a dry run; --yes skips the question)");
        return Ok(false);
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// The config without the part `rstack setup ssh` wrote.
fn without_block(config: &str) -> String {
    let mut inside = false;
    let mut rest = String::new();
    for line in config.split_inclusive('\n') {
        match line.trim() {
            BLOCK_START => inside = true,
            BLOCK_END => inside = false,
            _ if !inside => rest.push_str(line),
            _ => {}
        }
    }
    rest
}

/// The config with our part first: ssh uses the first value it finds, so the agent set here
/// wins over any below, and `IdentityFile none` turns off the default ~/.ssh/id_* files.
fn with_block(config: &str, socket: &str) -> String {
    let rest = without_block(config);
    let rest = rest.trim_start_matches('\n');
    format!(
        "{BLOCK_START}\n\
         # Keys come only from the Bitwarden SSH agent. `rstack setup ssh` rewrites this part.\n\
         Host *\n  IdentityAgent \"{socket}\"\n  IdentityFile none\n\
         {BLOCK_END}\n{}{rest}",
        if rest.is_empty() { "" } else { "\n" }
    )
}

/// Where the Bitwarden desktop app puts its SSH agent socket, for the sockets that exist:
/// the direct download, then the Mac App Store, snap and flatpak builds.
fn bitwarden_sockets(ctx: &Ctx) -> Vec<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    [
        ".bitwarden-ssh-agent.sock",
        "Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock",
        "snap/bitwarden/current/.bitwarden-ssh-agent.sock",
        ".var/app/com.bitwarden.desktop/data/.bitwarden-ssh-agent.sock",
    ]
    .iter()
    .map(|path| ctx.home.join(path))
    .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket()))
    .collect()
}

fn bitwarden_installed(ctx: &Ctx) -> bool {
    Path::new("/Applications/Bitwarden.app").exists()
        || ctx.home.join("Applications/Bitwarden.app").exists()
        || which("bitwarden").is_some()
}

/// `ssh-add -L` from the first agent that has keys. Bitwarden's agent is asked directly, so
/// it is found even in a shell that started before the agent was turned on. Over SSH the
/// forwarded agent comes first, as in .zshenv.
fn agent_keys(bitwarden: &[PathBuf]) -> String {
    let list = |socket: Option<&Path>| {
        let mut command = Command::new("ssh-add");
        command.arg("-L").stderr(Stdio::null());
        if let Some(socket) = socket {
            command.env("SSH_AUTH_SOCK", socket);
        }
        let text = command.output().map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
        text.ok().filter(|text| text.lines().any(|line| parse_key(line, None).is_some()))
    };
    let mut agents: Vec<Option<&Path>> = bitwarden.iter().map(|path| Some(path.as_path())).collect();
    if std::env::var_os("SSH_CONNECTION").is_some() {
        agents.insert(0, None);
    } else {
        agents.push(None);
    }
    agents.into_iter().find_map(list).unwrap_or_default()
}

/// Why Bitwarden gave no key, when it is on this machine.
fn bitwarden_hint(installed: bool, socket: bool) -> Option<&'static str> {
    match (installed, socket) {
        (_, true) => Some(
            "Bitwarden's SSH agent is on but has no keys. Unlock Bitwarden, check that the vault\n\
             has an \"SSH key\" item, then run this again.",
        ),
        (true, false) => Some(
            "Bitwarden is installed but its SSH agent is off. In Bitwarden: Settings >\n\
             \"Enable SSH agent\". Then run this again.",
        ),
        (false, false) => None,
    }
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
    fn says_why_bitwarden_gave_no_key() {
        assert!(bitwarden_hint(true, false).unwrap().contains("Enable SSH agent"));
        assert!(bitwarden_hint(true, true).unwrap().contains("Unlock"));
        assert!(bitwarden_hint(false, true).unwrap().contains("Unlock"));
        assert_eq!(bitwarden_hint(false, false), None);
    }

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

    #[test]
    fn the_ssh_config_block_comes_first_and_is_written_once() {
        let socket = "~/.bitwarden-ssh-agent.sock";
        let fresh = with_block("", socket);
        assert!(fresh.starts_with(BLOCK_START) && fresh.ends_with(&format!("{BLOCK_END}\n")), "{fresh}");
        let mine = "Host x\n  IdentityFile ~/.ssh/x\n\nHost *\n  ForwardAgent no\n";
        let both = with_block(mine, socket);
        assert!(both.starts_with(BLOCK_START) && both.ends_with(&format!("{BLOCK_END}\n\n{mine}")), "{both}");
        assert_eq!(with_block(&both, socket), both);
        assert_eq!(without_block(&both).trim_start(), mine);
        // Another socket replaces the block.
        let moved = with_block(&both, "~/other.sock");
        assert!(moved.contains("other.sock") && !moved.contains("bitwarden-ssh-agent"), "{moved}");
        assert_eq!(moved.matches(BLOCK_START).count(), 1);
    }
}
