# Tracked in a PUBLIC repo. Secrets and per-machine settings go in ~/.zshrc.local.
export PATH="$HOME/.local/bin:$PATH"

# bun (completions are loaded after compinit by source-terminal.zsh)
export BUN_INSTALL="$HOME/.bun"
export PATH="$BUN_INSTALL/bin:$PATH"

# .zprofile sets HOMEBREW_PREFIX; asking brew for it again would slow every shell.
if [[ -n $HOMEBREW_PREFIX ]]; then
  export CFLAGS="-I$HOMEBREW_PREFIX/include"
  export LDFLAGS="-L$HOMEBREW_PREFIX/lib"
fi

source "$HOME/.config/zsh/source-terminal.zsh"

for dir in "$HOME/flutter/bin" /Library/TeX/texbin; do
  [[ -d $dir ]] && export PATH="$dir:$PATH"
done
unset dir

if [[ -r "$HOME/.zshrc.local" ]]; then source "$HOME/.zshrc.local"; fi
