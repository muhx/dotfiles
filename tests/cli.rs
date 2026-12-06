//! End-to-end checks against a copy of the repo and a throwaway HOME.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    root: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        fs::create_dir(&repo).unwrap();
        fs::create_dir(root.path().join("home")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR"));
        for item in [
            "home", "packages", "iterm2", ".githooks", ".gitignore", "Brewfile", "rstack.toml",
            "zshrc.local.example", "ssh_config.example",
        ] {
            let status = Command::new("cp")
                .arg("-R")
                .arg(source.join(item))
                .arg(&repo)
                .status()
                .unwrap();
            assert!(status.success());
        }
        Self { root }
    }

    fn repo(&self) -> PathBuf {
        self.root.path().join("repo")
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn command(&self, program: &str, home: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("RSTACK_REPO")
            .current_dir(home);
        command
    }

    fn rstack_in(&self, repo: &Path, home: &Path, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_rstack"), home)
            .arg("--repo")
            .arg(repo)
            .args(args)
            .output()
            .unwrap()
    }

    fn rstack(&self, args: &[&str]) -> Output {
        self.rstack_in(&self.repo(), &self.home(), args)
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.rstack(args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        text(&out)
    }

    fn link(&self) {
        self.ok(&["apply", "--link-only"]);
    }

    fn identity(&self) -> String {
        let out = self
            .command("git", &self.home())
            .args(["config", "--global", "--includes", "user.name"])
            .output()
            .unwrap();
        text(&out).trim().to_string()
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Every path below a directory, with file contents or link targets.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            found.push((path.clone(), Vec::new()));
            found.extend(snapshot(&path));
        } else if meta.is_symlink() {
            let target = fs::read_link(&path).unwrap();
            found.push((path, target.into_os_string().into_encoded_bytes()));
        } else {
            let contents = fs::read(&path).unwrap();
            found.push((path, contents));
        }
    }
    found.sort();
    found
}

fn backups(home: &Path) -> usize {
    let dir = home.join(".dotfiles-backup");
    if !dir.exists() {
        return 0;
    }
    snapshot(&dir).iter().filter(|(p, _)| !p.is_dir()).count()
}

#[test]
fn link_only_links_backs_up_and_is_idempotent() {
    let s = Sandbox::new();
    let home = s.home();
    fs::write(home.join(".zshrc"), "old zshrc\n").unwrap();
    fs::write(home.join(".gitconfig"), "[user]\n\tname = Old Name\n").unwrap();
    s.link();

    for file in [".zshrc", ".config/starship.toml"] {
        assert_eq!(
            fs::read_link(home.join(file)).unwrap(),
            s.repo().join("home").join(file)
        );
    }
    assert!(snapshot(&home.join(".dotfiles-backup"))
        .iter()
        .any(|(p, c)| p.ends_with(".zshrc") && c == b"old zshrc\n"));
    assert_eq!(s.identity(), "Old Name");
    let local = home.join(".zshrc.local");
    assert_eq!(fs::metadata(&local).unwrap().permissions().mode() & 0o777, 0o600);
    if cfg!(target_os = "linux") {
        assert!(!home.join("Library").exists(), "iTerm2 profile copied on Linux");
    }

    fs::write(&local, "keep me\n").unwrap();
    let before = snapshot(&home);
    s.link();
    assert_eq!(before, snapshot(&home), "second run changed something");
}

/// A copy that keeps links as links, like actions/checkout makes, must not be able to
/// write into the repo.
fn assert_gitconfig_isolated(s: &Sandbox, label: &str) {
    let gitconfig = s.home().join(".gitconfig");
    assert!(fs::symlink_metadata(&gitconfig).unwrap().is_file(), "{label}: it is a link");
    let checkout = s.root.path().join(format!("checkout-{label}"));
    fs::create_dir(&checkout).unwrap();
    let copied = Command::new("cp")
        .arg("-P")
        .arg(&gitconfig)
        .arg(checkout.join(".gitconfig"))
        .status()
        .unwrap();
    assert!(copied.success());
    let added = s
        .command("git", &checkout)
        .args(["config", "--global", "--add", "safe.directory", "/sim/repo"])
        .status()
        .unwrap();
    assert!(added.success());
    for file in [s.repo().join("home/.gitconfig"), gitconfig] {
        assert!(
            !fs::read_to_string(&file).unwrap().contains("/sim/repo"),
            "{label}: temporary write leaked into {}",
            file.display()
        );
    }
}

#[test]
fn gitconfig_stays_a_real_file_through_upgrades() {
    let s = Sandbox::new();
    let gitconfig = s.home().join(".gitconfig");
    fs::write(&gitconfig, "[user]\n\tname = Old Name\n").unwrap();
    s.link();
    assert_gitconfig_isolated(&s, "real-file");

    fs::remove_file(&gitconfig).unwrap();
    symlink(s.repo().join("home/.gitconfig"), &gitconfig).unwrap();
    s.link();
    assert_gitconfig_isolated(&s, "old-link");
    assert_eq!(s.identity(), "Old Name");
}

#[test]
fn a_managed_gitconfig_is_never_copied_to_the_local_file() {
    let s = Sandbox::new();
    let second = s.root.path().join("clone2");
    assert!(Command::new("cp").arg("-R").arg(s.repo()).arg(&second).status().unwrap().success());
    for repo in [s.repo(), s.repo(), second] {
        let out = s.rstack_in(&repo, &s.home(), &["apply", "--link-only"]);
        assert!(out.status.success(), "{}", text(&out));
    }
    assert!(!s.home().join(".gitconfig.local").exists());
    let list = s
        .command("git", &s.home())
        .args(["config", "--global", "--includes", "--list"])
        .output()
        .unwrap();
    assert!(list.status.success(), "{}", text(&list));
}

#[test]
fn upgrading_from_install_sh_keeps_the_local_file_absent() {
    let s = Sandbox::new();
    let old = "# Managed by dotfiles install.sh. Untracked: git config --global writes here.\n\
         [include]\n\tpath = /somewhere/else/home/.gitconfig\n";
    fs::write(s.home().join(".gitconfig"), old).unwrap();
    s.link();
    assert!(!s.home().join(".gitconfig.local").exists());
}

#[test]
fn moving_the_clone_relinks_and_keeps_global_git_settings() {
    let s = Sandbox::new();
    s.link();
    let set = s
        .command("git", &s.home())
        .args(["config", "--global", "user.name", "Set Later"])
        .status()
        .unwrap();
    assert!(set.success());

    let moved = s.root.path().join(".dotfiles");
    fs::rename(s.repo(), &moved).unwrap();
    let out = s.rstack_in(&moved, &s.home(), &["apply", "--link-only"]);
    assert!(out.status.success(), "{}", text(&out));

    assert_eq!(fs::read_link(s.home().join(".zshrc")).unwrap(), moved.join("home/.zshrc"));
    assert_eq!(s.identity(), "Set Later");
    let config = fs::read_to_string(s.home().join(".gitconfig")).unwrap();
    assert_eq!(config.matches("path = ").count(), 1, "{config}");
    assert!(config.contains(moved.join("home/.gitconfig").to_str().unwrap()), "{config}");
    let status = text(&s.rstack_in(&moved, &s.home(), &["status"]));
    for problem in ["config ", "gitconfig"] {
        assert!(!status.contains(problem), "{status}");
    }
}

#[test]
fn a_directory_linked_into_the_repo_is_left_alone() {
    let s = Sandbox::new();
    symlink(s.repo().join("home/.config"), s.home().join(".config")).unwrap();
    s.link();
    let tracked = s.repo().join("home/.config/starship.toml");
    assert!(fs::symlink_metadata(tracked).unwrap().is_file(), "repo file was replaced");
}

#[test]
fn dry_run_changes_nothing() {
    let s = Sandbox::new();
    fs::write(s.home().join(".zshrc"), "old zshrc\n").unwrap();
    fs::write(s.home().join(".gitconfig"), "[user]\n\tname = Old Name\n").unwrap();
    let before = snapshot(s.root.path());
    let out = s.ok(&["apply", "--link-only", "--dry-run"]);
    assert!(out.contains("would link"), "{out}");
    assert_eq!(before, snapshot(s.root.path()));
}

#[test]
fn status_reports_drift_in_config_files() {
    let s = Sandbox::new();
    let out = s.rstack(&["status"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("config missing"), "{}", text(&out));
    s.link();
    // Packages and tools depend on the machine running the test; config must be clean.
    let after = text(&s.rstack(&["status"]));
    for problem in ["config ", "file missing", "gitconfig", "copy out of date"] {
        assert!(!after.contains(problem), "{after}");
    }
}

#[test]
fn add_tracks_a_file_and_links_it() {
    let s = Sandbox::new();
    let file = s.home().join(".config/tmux/tmux.conf");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "set -g mouse on\n").unwrap();

    s.ok(&["add", ".config/tmux/tmux.conf", "--dry-run"]);
    let tracked = s.repo().join("home/.config/tmux/tmux.conf");
    assert!(!tracked.exists());

    s.ok(&["add", ".config/tmux/tmux.conf"]);
    assert_eq!(fs::read_to_string(&tracked).unwrap(), "set -g mouse on\n");
    assert_eq!(fs::read_link(&file).unwrap(), tracked);
    assert_eq!(backups(&s.home()), 1);
    assert!(s.ok(&["add", ".config/tmux/tmux.conf"]).contains("already tracked"));
}

#[test]
fn add_refuses_risky_files_and_changes_nothing() {
    let s = Sandbox::new();
    let home = s.home();
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::write(home.join(".ssh/config"), "Host x\n").unwrap();
    fs::write(home.join(".zshrc.local"), "x\n").unwrap();
    fs::write(home.join(".vimrc"), "syntax on\n").unwrap();
    // Built at run time so this file passes the secret check itself.
    fs::write(home.join(".secretrc"), format!("export DEMO_API_{}=abcdefgh12345678\n", "KEY"))
        .unwrap();
    fs::write(home.join(".mailrc"), format!("from someone{}example.org\n", "@")).unwrap();
    fs::write(home.join(".binary"), b"a\0b").unwrap();
    fs::write(home.join(".zshrc"), "a different zshrc\n").unwrap();
    symlink(home.join(".ssh/config"), home.join(".sneaky")).unwrap();
    symlink(home.join(".ssh"), home.join("innocent")).unwrap();
    fs::write(s.root.path().join("outside"), "x\n").unwrap();

    let before = snapshot(s.root.path());
    for bad in [
        ".ssh/config", ".zshrc.local", ".secretrc", ".mailrc", ".binary", ".zshrc", ".sneaky",
        "innocent/config", "../outside", ".ssh", "no-such-file",
    ] {
        // A good file in the same command must not be added either.
        let out = s.rstack(&["add", ".vimrc", bad]);
        assert!(!out.status.success(), "accepted {bad}: {}", text(&out));
        assert_eq!(before, snapshot(s.root.path()), "{bad} changed something");
    }
}

#[test]
fn help_covers_every_command() {
    let s = Sandbox::new();
    let top = s.ok(&["help"]);
    for command in ["apply", "sync", "status", "doctor", "upgrade", "add", "pkg", "setup", "Examples:"] {
        assert!(top.contains(command), "{command} missing from:\n{top}");
    }
    assert_eq!(top, s.ok(&["--help"]));
    for command in [&["sync"][..], &["setup", "git"], &["pkg", "add"], &["apply"]] {
        let mut args = vec!["help"];
        args.extend(command);
        assert!(s.ok(&args).contains("Usage: rstack"), "{command:?}");
    }
    // Help needs no repo, so it works before anything is set up.
    let out = s.rstack_in(&s.home(), &s.home(), &["help"]);
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn pkg_add_edits_the_lists() {
    let s = Sandbox::new();
    s.ok(&["pkg", "add", "ripgrep", "--to", "common,brew"]);
    let listing = s.ok(&["pkg", "list"]);
    assert_eq!(listing.matches("ripgrep").count(), 2, "{listing}");
    assert!(!s.rstack(&["pkg", "add", "zsh-", "--to", "apt"]).status.success());
    assert!(!s.rstack(&["pkg", "add", "vim"]).status.success(), "--to is required");
}

#[test]
fn hook_is_installed_as_a_copy() {
    let s = Sandbox::new();
    let git = |args: &[&str]| {
        s.command("git", &s.home())
            .arg("-C")
            .arg(s.repo())
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());
    assert!(git(&["config", "core.hooksPath", ".githooks"]).status.success());
    s.link();
    let hook = s.repo().join(".git/hooks/pre-commit");
    assert_eq!(
        fs::read(&hook).unwrap(),
        fs::read(s.repo().join(".githooks/pre-commit")).unwrap()
    );
    assert!(fs::symlink_metadata(&hook).unwrap().is_file());
    assert_ne!(fs::metadata(&hook).unwrap().permissions().mode() & 0o111, 0);
    assert!(!git(&["config", "--local", "core.hooksPath"]).status.success());
}

#[test]
fn sync_pulls_then_links_what_is_new() {
    let s = Sandbox::new();
    let origin = s.root.path().join("origin");
    let git = |dir: &Path, args: &[&str]| {
        let out = s
            .command("git", &s.home())
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=test", "-c", "user.email=test", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
    };
    git(&s.repo(), &["init", "-q", "-b", "main"]);
    git(&s.repo(), &["add", "-A"]);
    git(&s.repo(), &["commit", "-qm", "first"]);
    git(s.root.path(), &["clone", "-q", "--bare", "repo", "origin"]);
    git(&s.repo(), &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&s.repo(), &["fetch", "-q", "origin"]);
    git(&s.repo(), &["branch", "-q", "--set-upstream-to=origin/main"]);

    // Another machine pushes a new config file.
    let other = s.root.path().join("other");
    git(s.root.path(), &["clone", "-q", "origin", "other"]);
    fs::write(other.join("home/.newrc"), "new\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-qm", "second"]);
    git(&other, &["push", "-q", "origin", "HEAD:main"]);

    let dry = s.ok(&["sync", "--link-only", "--dry-run"]);
    assert!(dry.contains("pull --ff-only"), "{dry}");
    assert!(!s.repo().join("home/.newrc").exists(), "dry run pulled");

    s.ok(&["sync", "--link-only", "--no-pull"]);
    assert!(!s.home().join(".newrc").exists(), "--no-pull pulled");

    s.ok(&["sync", "--link-only"]);
    assert_eq!(
        fs::read_link(s.home().join(".newrc")).unwrap(),
        s.repo().join("home/.newrc")
    );

    // A pull that cannot fast-forward stops before anything else.
    fs::write(s.repo().join("home/.localrc"), "local\n").unwrap();
    git(&s.repo(), &["add", "-A"]);
    git(&s.repo(), &["commit", "-qm", "local"]);
    fs::write(other.join("home/.thirdrc"), "third\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-qm", "third"]);
    git(&other, &["push", "-q", "origin", "HEAD:main"]);
    let out = s.rstack(&["sync", "--link-only"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("--no-pull"), "{}", text(&out));
    assert!(!s.home().join(".localrc").exists());
}

/// `gh` and `ssh-add` are stubbed: the account has no keys until `gh api -f` adds them.
#[test]
fn setup_git_takes_identity_and_keys_from_github() {
    let s = Sandbox::new();
    s.link();
    let bin = s.root.path().join("bin");
    let state = s.root.path().join("gh-state");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&state).unwrap();
    let stub = |name: &str, body: &str| {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    stub("ssh-add", "echo 'ssh-ed25519 AAAAagentkey Vault key'\n");
    stub(
        "gh",
        &format!(
            r#"state={}
echo "$*" >> "$state/calls"
case "$1 $2" in
  "auth status") exit 0 ;;
  "auth refresh") touch "$state/scope"; exit 0 ;;
  "api user") printf 'octo\n42\n\n'; exit 0 ;;
esac
[ "$1" = api ] || exit 1
for arg in "$@"; do
  case $arg in user/keys | user/ssh_signing_keys) endpoint=$arg ;; key=*) key=${{arg#key=}} ;; esac
done
file="$state/$(basename "$endpoint")"
if [ "$endpoint" = user/ssh_signing_keys ] && [ ! -e "$state/scope" ]; then exit 1; fi
if [ -n "${{key:-}}" ]; then echo "$key" >> "$file"; else cat "$file" 2>/dev/null; fi
exit 0
"#,
            state.display()
        ),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        let out = s
            .command(env!("CARGO_BIN_EXE_rstack"), &s.home())
            .env("PATH", &path)
            .arg("--repo")
            .arg(s.repo())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        text(&out)
    };
    let global = |key: &str| {
        let out = s
            .command("git", &s.home())
            .args(["config", "--global", "--includes", "--get", key])
            .output()
            .unwrap();
        text(&out).trim().to_string()
    };
    // A signing setting written by `git config --global` would win over the local file.
    let old = s
        .command("git", &s.home())
        .args(["config", "--global", "user.signingkey", "/old/key.pub"])
        .status()
        .unwrap();
    assert!(old.success());

    let before = snapshot(&s.home());
    let dry = run(&["setup", "git", "--dry-run"]);
    assert!(dry.contains("would run: gh api --silent user/keys"), "{dry}");
    assert_eq!(before, snapshot(&s.home()), "dry run changed something");
    assert!(!state.join("keys").exists(), "dry run added a key");

    let out = run(&["setup", "git"]);
    assert_eq!(global("user.name"), "octo");
    assert_eq!(global("user.email"), format!("42+octo{}users.noreply.github.com", "@"));
    assert_eq!(global("user.signingkey"), "key::ssh-ed25519 AAAAagentkey");
    assert_eq!(global("gpg.format"), "ssh");
    assert_eq!(global("commit.gpgsign"), "true");
    let signers = fs::read_to_string(s.home().join(".config/git/allowed_signers")).unwrap();
    assert!(signers.ends_with("namespaces=\"git\" ssh-ed25519 AAAAagentkey\n"), "{signers}");
    assert_eq!(global("gpg.ssh.allowedSignersFile"), "~/.config/git/allowed_signers");
    for kind in ["keys", "ssh_signing_keys"] {
        assert_eq!(fs::read_to_string(state.join(kind)).unwrap(), "ssh-ed25519 AAAAagentkey\n", "{out}");
    }
    assert!(fs::read_to_string(state.join("calls")).unwrap().contains("title=Vault key"));
    let tracked = fs::read_to_string(s.repo().join("home/.gitconfig")).unwrap();
    assert!(!tracked.contains("octo"), "identity written into the repo");

    // A second run adds no key and keeps an email that is already set.
    let again = run(&["setup", "git"]);
    assert_eq!(again.matches("already on GitHub").count(), 2, "{again}");
    assert!(again.contains("user.email: kept"), "{again}");
    assert_eq!(fs::read_to_string(state.join("keys")).unwrap().lines().count(), 1);
    let signers = fs::read_to_string(s.home().join(".config/git/allowed_signers")).unwrap();
    assert_eq!(signers.lines().count(), 1, "{signers}");
}

/// `ssh-add` is stubbed, and a real socket stands in for the Bitwarden agent.
#[test]
fn setup_ssh_uses_only_bitwarden_and_deletes_other_keys() {
    let s = Sandbox::new();
    let home = s.home();
    let bin = s.root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("ssh-add"), "#!/bin/sh\necho 'ssh-ed25519 AAAAvault Vault key'\n").unwrap();
    fs::set_permissions(bin.join("ssh-add"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        s.command(env!("CARGO_BIN_EXE_rstack"), &home)
            .env("PATH", &path)
            .stdin(std::process::Stdio::null())
            .arg("--repo")
            .arg(s.repo())
            .args(args)
            .output()
            .unwrap()
    };
    let ssh = home.join(".ssh");
    fs::create_dir(&ssh).unwrap();
    // Built at run time so this file passes the secret check itself.
    let private = format!("-----BEGIN OPENSSH PRIVATE {}-----\nnot a real key\n", "KEY");
    let config = "Host x\n  IdentityFile ~/.ssh/id_old\n";
    for (name, contents) in [
        ("config", config),
        ("known_hosts", "example.org ssh-ed25519 AAAAhost\n"),
        ("authorized_keys", "ssh-ed25519 AAAAother someone\n"),
        ("id_vault", private.as_str()),
        ("id_vault.pub", "ssh-ed25519 AAAAvault me\n"),
        ("id_old", private.as_str()),
        ("id_old.pub", "ssh-ed25519 AAAAold me\n"),
        ("id_old-cert.pub", "ssh-ed25519-cert-v01 AAAAcert me\n"),
        ("vault_only.pub", "ssh-ed25519 AAAAvault me\n"),
        ("orphan.pub", "ssh-ed25519 AAAAorphan me\n"),
    ] {
        fs::write(ssh.join(name), contents).unwrap();
    }
    let names = || {
        let mut names: Vec<_> = fs::read_dir(&ssh)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names.join(" ")
    };

    // Without the agent, nothing changes.
    let before = snapshot(&home);
    let out = run(&["setup", "ssh", "--yes"]);
    assert!(!out.status.success() && text(&out).contains("not running"), "{}", text(&out));
    assert_eq!(before, snapshot(&home));

    let _agent = std::os::unix::net::UnixListener::bind(home.join(".bitwarden-ssh-agent.sock")).unwrap();
    // The socket itself cannot be read, so only ~/.ssh is compared.
    let before = snapshot(&ssh);
    let dry = run(&["setup", "ssh", "--yes", "--dry-run"]);
    assert!(dry.status.success() && text(&dry).contains("would delete"), "{}", text(&dry));
    assert_eq!(before, snapshot(&ssh), "dry run changed something");

    // With nobody to answer, the key that is not in the vault stays, with its files.
    let out = run(&["setup", "ssh"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(names(), "authorized_keys config id_old id_old-cert.pub id_old.pub known_hosts vault_only.pub");
    let written = fs::read_to_string(ssh.join("config")).unwrap();
    assert!(written.starts_with("# >>> rstack setup ssh >>>"), "{written}");
    assert!(written.contains("IdentityAgent \"~/.bitwarden-ssh-agent.sock\"\n  IdentityFile none\n"), "{written}");
    assert!(written.ends_with(config), "{written}");
    assert!(text(&out).contains("still names a key file"), "{}", text(&out));

    let out = run(&["setup", "ssh", "--yes"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(names(), "authorized_keys config known_hosts vault_only.pub");
    assert_eq!(fs::read_to_string(ssh.join("config")).unwrap(), written);
    assert_eq!(fs::read_to_string(ssh.join("known_hosts")).unwrap(), "example.org ssh-ed25519 AAAAhost\n");
}

#[test]
fn doctor_runs_the_checks_and_status_reports_settings() {
    let s = Sandbox::new();
    let manifest = r#"
[[check]]
name = "passes"
run = 'true'
hint = "nothing"

[[check]]
name = "fails"
run = 'echo "found a problem"; exit 3'
hint = "do the fix"

[[check]]
name = "other system"
os = ["OTHER"]
run = 'false'
hint = "never shown"

[[setting]]
name = "marker exists"
check = 'test -e "$HOME/marker"'
run = 'touch "$HOME/marker"'
"#;
    let other = if cfg!(target_os = "macos") { "linux" } else { "macos" };
    fs::write(s.repo().join("rstack.toml"), manifest.replace("OTHER", other)).unwrap();

    let out = s.rstack(&["doctor"]);
    let report = text(&out);
    assert_eq!(out.status.code(), Some(1), "{report}");
    for expected in ["ok    passes", "FAIL  fails", "found a problem", "fix: do the fix", "1 check(s) failed"] {
        assert!(report.contains(expected), "{expected} missing from:\n{report}");
    }
    assert!(!report.contains("other system"), "{report}");

    assert!(text(&s.rstack(&["status"])).contains("setting not applied: marker exists"));
    fs::write(s.home().join("marker"), "").unwrap();
    assert!(!text(&s.rstack(&["status"])).contains("setting not applied"));
}

#[test]
fn a_broken_manifest_stops_before_any_change() {
    let s = Sandbox::new();
    fs::write(s.repo().join("rstack.toml"), "[[tools]]\n").unwrap();
    let before = snapshot(&s.home());
    assert!(!s.rstack(&["apply", "--link-only"]).status.success());
    assert_eq!(before, snapshot(&s.home()));
}
