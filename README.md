# dotfiles

My productivity setup, managed by `rstack`, a small Rust CLI in this repo. It covers zsh + antidote plugins, Starship, fzf, zoxide, plus Fira Code, an iTerm2 profile and the Bitwarden SSH agent on macOS. Works on Mac and on Linux servers (Ubuntu, Debian, Rocky Linux).

## Install on a new Mac

1. Install [Homebrew](https://brew.sh) (it also installs git).
2. Run:

```sh
git clone https://github.com/muhx/dotfiles.git ~/.dotfiles
~/.dotfiles/bootstrap.sh
```

3. Set up git and GitHub (see [Git and GitHub](#git-and-github)):

```sh
rstack setup git
```

4. In iTerm2: Settings > Profiles > "Source Mac" > Other Actions > Set as Default. Open a new window.

## Install on a Linux server

Ubuntu, Debian and Rocky Linux are supported. Other apt or dnf distros (Alma, CentOS Stream, Fedora) should work too. You need `git` and `sudo` (or root):

```sh
sudo apt-get install -y git    # Rocky: sudo dnf install -y git
git clone https://github.com/muhx/dotfiles.git ~/.dotfiles
~/.dotfiles/bootstrap.sh
```

`bootstrap.sh` makes sure git, curl, a C compiler and Rust 1.85+ are there (installing Rust with rustup, or with Homebrew on macOS), builds `rstack` into `~/.local/bin`, then runs `rstack apply`. The first build downloads Rust crates and takes a while.

Then do step 3 above and log in again. On a server, connect with `ssh -A` so step 3 can see your key. What `rstack apply` does on Linux:

- Installs the [system packages](#packages) with apt or dnf. On Rocky it enables EPEL first, for htop. It adds GitHub's apt or dnf repo for `gh`.
- Installs the tools in [`rstack.toml`](rstack.toml) (antidote, fzf, Starship, zoxide, and Node.js 26 with npm) for your user under `~/.local`, because distro versions are often too old (`fzf --zsh` needs 0.48+). Node.js is installed this way on macOS too.
- Installs Rust with rustup into `~/.cargo` to build the alias-tips helper, unless cargo 1.85+ is already there.
- Changes your login shell to zsh.

With no sudo, ask an admin for `zsh git curl tar gcc` (and the C library headers, `libc6-dev` or `glibc-devel`) and run `./bootstrap.sh --no-root`, which skips the system packages and the shell change. iTerm2, fonts and the `macos` zsh plugin are skipped on Linux. The font belongs to the terminal you connect from.

Keep the clone where it is: files in `$HOME` are symlinks into it. To move it, move the directory and run `./bootstrap.sh --link-only` from the new place. That rebuilds `rstack` for the new path, relinks the files and repoints `~/.gitconfig`. The exception is `~/.gitconfig`, a real untracked file that includes `home/.gitconfig`. Tools that run `git config --global` write there, not into this repo. A symlink would not do: `actions/checkout` on a self-hosted runner copies it as a symlink and writes through it. Re-running `rstack apply` is safe. Replaced files are moved to `~/.dotfiles-backup/`. Use `rstack apply --link-only` to skip package, tool and plugin setup.

On a machine that already has its own `.zshrc`, move any secrets and custom lines you need from the backup into `~/.zshrc.local`.

## Commands

| Command | What it does |
|---|---|
| `rstack help` | Lists the commands, with examples. `rstack help <command>` (or `<command> --help`) shows one command's options, such as `rstack help setup git`. |
| `rstack apply` | Installs packages and tools, links config files, sets up zsh. Takes `--dry-run`, `--link-only` and `--no-root`. |
| `rstack sync` | Day-to-day update: `git pull --ff-only`, then links config files and installs only the packages and tools that are missing. It upgrades nothing. If the pull changed `rstack` itself, it rebuilds and restarts. Takes `--no-pull`, `--dry-run`, `--link-only` and `--no-root`. |
| `rstack doctor` | Runs the security checks in [`rstack.toml`](rstack.toml) and says how to fix what fails. Exit code 1 if any does. Changes nothing. |
| `rstack upgrade` | Newer versions: `brew bundle` (or apt/dnf), the tools in `rstack.toml`, and the zsh plugin pins. Takes `--dry-run` and `--no-root`. |
| `rstack status` | Lists what differs from the repo: system packages, tools, config links, seed and copied files, the git hook. Exit code 1 if anything does. It does not check zsh plugins, the login shell or versions. |
| `rstack add <file>...` | Starts tracking config files: copies them into `home/`, then links them. Takes `--dry-run`. |
| `rstack setup git` | Takes your git identity and SSH keys from your GitHub account. See [Git and GitHub](#git-and-github). Takes `--key <name>` and `--dry-run`. |
| `rstack setup ssh` | Makes the Bitwarden SSH agent the only source of SSH keys and deletes the key files in `~/.ssh`. See [SSH keys in Bitwarden](#ssh-keys-in-bitwarden). Takes `--yes` and `--dry-run`. |
| `rstack pkg add <name>... --to <list>` | Adds packages to `common`, `apt`, `dnf` or `brew` (several: `--to common,brew`; `--cask` for casks). |
| `rstack pkg list` | Prints the package lists. |

`rstack` uses the clone it was built from. To use another, pass `--repo <dir>` or set `RSTACK_REPO`.

## Add to your setup

None of these need Rust changes. They edit the repo only, so commit them to share them.

**A config file:**

```sh
rstack add ~/.config/tmux/tmux.conf
```

`add` refuses links, binary files, files outside your home directory, paths that usually hold credentials (such as `~/.ssh` or `*.local`), and anything the secret check rejects. If any file is refused, none are added. These checks cannot catch every secret, so read the file before you commit it.

**A package:**

```sh
rstack pkg add ripgrep --to common,brew
rstack apply
```

| File | Installed on |
|---|---|
| `packages/common.txt` | all Linux servers (same name on apt and dnf) |
| `packages/apt.txt` | Ubuntu and Debian only |
| `packages/dnf.txt` | Rocky and other dnf distros only |
| `Brewfile` | macOS |

The Linux lists take one package name per line, and `#` starts a comment. `--link-only` and `--no-root` skip system packages. `rstack` handles `gh` (it needs GitHub's repo) and `curl` on dnf distros (added only if missing, because Rocky's `curl-minimal` conflicts with it). Removing a name does not uninstall the package.

**Anything else:** edit [`rstack.toml`](rstack.toml). `rstack` is the runner and this file is the list of what it runs. Each kind is explained there:

| Section | What it is | Run by |
|---|---|---|
| `[[tool]]` | A tool installed per user with a script. Skipped once it is there. | `sync`, `apply`, `upgrade` |
| `[[seed]]` | A file created once, then left to you (`~/.zshrc.local`, `~/.ssh/config`). | `sync`, `apply` |
| `[[copy]]` | A file copied whenever it differs. | `sync`, `apply` |
| `[[default]]` | A macOS preference (`defaults write`). | `sync`, `apply` |
| `[[setting]]` | A machine setting with a `check` and a `run` script, such as the screen lock or Touch ID for sudo. It may ask for your password. | `sync`, `apply` |
| `[[check]]` | A security check that only reports, with a hint for fixing it. | `doctor` |

`rstack status` lists the defaults and settings that are not in place. `--link-only` skips tools, defaults and settings.

**A zsh plugin:** add it to `home/.zsh_plugins.txt` with `pin:<full commit SHA>`. Every plugin is pinned, so a shell only runs plugin code that is recorded in this repo. `rstack upgrade` moves the pins to the newest commits; review that diff, then commit it.

## Sync changes

Linked files change in the repo as soon as you edit them. For iTerm2, run `./export-iterm.sh` first. It exports only allowlisted settings. It keeps the committed Triggers and Keyboard Map unless you review yours and pass `--include-bindings`.

```sh
cd ~/.dotfiles && git status && git diff   # review: this repo is public
git switch -c chore/update-config
git add <files>                           # includes new files from `rstack add`
git commit -m "update config" && git push -u origin HEAD
```

On the other machine: `rstack sync`. It pulls, rebuilds `rstack` if its code changed, links new config files and installs packages and tools that are not there yet. Local commits that are not pushed, or local edits that conflict, stop the pull: push or sort them out first, or pass `--no-pull`.

`sync` differs from `apply` on packages only: `apply` on macOS runs `brew bundle`, which may also upgrade what is listed. `sync` installs a missing cask with `--adopt`, so an app you installed by hand is taken over by Homebrew when it is the same version.

## Git and GitHub

`rstack setup git` makes this machine use your GitHub account. Run it again any time; it only changes what differs.

- **Login:** runs `gh auth login` if `gh` is not logged in, and asks for the extra permission that signing keys need.
- **Identity:** sets `user.name` to your GitHub username. It keeps a `user.email` that is already set. Otherwise it uses your public GitHub email, or GitHub's private `noreply` address if you have none.
- **SSH key:** asks Bitwarden's SSH agent directly, then the agent of your shell, and uses `~/.ssh/id_ed25519.pub` when neither has a key. If Bitwarden is installed but gives no key, it says whether the agent is off or the vault is locked. With several keys in the agent, pick one with `--key <part of its name>`.
- **GitHub keys:** adds that public key to your account as an authentication key and as a signing key, unless it is there already.
- **Signing:** turns on SSH signing for commits and tags with that key.

Everything it writes goes to `~/.gitconfig.local`, which is not tracked. A setting of the same name in `~/.gitconfig` would win over it, so the command removes that one. On a server, connect with `ssh -A` first so the command sees your key; commits there are signed only while the agent is forwarded.

## SSH keys in Bitwarden

SSH keys stay in the Bitwarden vault, and the desktop app's SSH agent serves them to `ssh` and `git`. The repo does this part:

- `Brewfile` installs the Bitwarden desktop app on macOS.
- `home/.zshenv` points `SSH_AUTH_SOCK` at the Bitwarden agent when its socket exists. A machine without Bitwarden keeps its own agent, and a shell reached over SSH keeps the forwarded one.

You do this part once per machine:

1. In Bitwarden: Settings > Enable SSH agent. Add or import your keys as "SSH key" items.
2. Open a new terminal. `ssh-add -L` lists the vault's keys, and `ssh -T git@github.com` checks GitHub.
3. Run `rstack setup git` to register the key with GitHub and sign commits with it.
4. Run `rstack setup ssh` to use only Bitwarden's keys on this machine.

`rstack setup ssh` needs the Bitwarden agent to be running with at least one key, and changes nothing otherwise. Try it with `--dry-run` first. It does two things:

- **`~/.ssh/config`:** writes a marked part at the top that sets `IdentityAgent` to the Bitwarden socket and `IdentityFile none`. ssh then takes keys only from Bitwarden, also in apps that were not started from zsh, and no longer tries `~/.ssh/id_*`. The rest of the file stays as it is. An `IdentityFile` line of your own still adds that file, so the command lists those lines.
- **Key files in `~/.ssh`:** deletes private keys with their `.pub` and `-cert.pub` files, and public keys that have no private key. There is no backup. A private key that is not in Bitwarden would be lost, so the command asks first for each one (`--yes` skips the question). A public key whose private key is in Bitwarden is kept. `config`, `known_hosts` and `authorized_keys` are not touched.

It does not remove keys from your GitHub account or from servers' `authorized_keys`. If git signed with a key file that is now gone, run `rstack setup git` again.

Linux servers have no desktop app. Connect with `ssh -A <host>`, or set `ForwardAgent yes` for hosts you trust in `~/.ssh/config`, and the server uses the keys from your Mac's Bitwarden.

## Security

- `rstack doctor` checks this machine: SSH keys on disk without a passphrase, keys from Bitwarden only (macOS), agent forwarding, commit signing, the GitHub login, and on macOS FileVault, the firewall, Gatekeeper and automatic updates. The checks are `[[check]]` entries in `rstack.toml`.
- `rstack sync` applies the `[[setting]]` entries: on macOS, locking the screen immediately and Touch ID for sudo. Both ask for your password the first time.
- `~/.ssh/config` is created once with agent forwarding off. Turn it on only for hosts you trust.
- zsh plugins are pinned to commits (see above). The tools in `rstack.toml` are not pinned: Starship and zoxide come from their own install scripts, at the newest version.
- Every commit goes through the secret checks in [Secrets](#secrets), and GitHub Actions runs them and `./test.sh` for every push and pull request.
- A command typed with a space in front is not saved to the shell history.

## Secrets

This repo is **public**. Keys, tokens, email and per-machine paths belong in `~/.zshrc.local` or `~/.gitconfig.local`, which are not tracked. Some installers append lines to `~/.zshrc`, which is the tracked file, so check the diff. Every commit is checked twice:

1. `.githooks/pre-commit` blocks common secret patterns and any email address. It needs nothing installed. `rstack sync` copies it into `.git/hooks`; re-run it to update the hook.
2. That hook then runs [`.pre-commit-config.yaml`](.pre-commit-config.yaml) where `pre-commit` is installed (it is in the `Brewfile`): `gitleaks`, a private-key check, a large-file check and a merge-conflict check. Without `pre-commit`, it runs `gitleaks` alone if that is installed.

Do not run `pre-commit install`; it would replace the hook from step 1. To check every tracked file by hand, run `pre-commit run --all-files`. To scan the whole history, run `gitleaks git .`. GitHub Actions runs the same config on every push and pull request.

These are a safety net, not a guarantee.

Do not run scripts from a pull request you have not reviewed.

## Not included

SSH and GPG keys, `gh` login, shell history, and app or agent configs.

## Development

`./test.sh` runs `cargo test` (unit tests, plus end-to-end tests against a temporary home directory), then checks the secret hook, the iTerm2 export and zsh syntax. It installs no system packages and does not touch your home directory. The first run downloads Rust crates.
