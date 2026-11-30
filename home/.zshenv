if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi

# Node.js 26 from rstuck.toml, including commands added by `npm install -g`.
if [ -d "$HOME/.local/share/node-v26/bin" ]; then export PATH="$HOME/.local/share/node-v26/bin:$PATH"; fi
