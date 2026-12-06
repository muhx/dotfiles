if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi

# Node.js 26 from rstack.toml, including commands added by `npm install -g`.
if [ -d "$HOME/.local/share/node-v26/bin" ]; then export PATH="$HOME/.local/share/node-v26/bin:$PATH"; fi

# Bitwarden SSH agent, when the desktop app is installed and its agent is enabled.
# Over SSH, keep the forwarded agent instead. The second path is the Mac App Store build.
if [[ -z $SSH_CONNECTION ]]; then
  for sock in "$HOME/.bitwarden-ssh-agent.sock" \
              "$HOME/Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock"; do
    [[ -S $sock ]] && { export SSH_AUTH_SOCK=$sock; break; }
  done
  unset sock
fi
