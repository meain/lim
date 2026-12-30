#!/usr/bin/env bash
# Builds the server and the desktop app together, then starts the app.
# The app starts the server if none is running. Arguments go to the app.
# A build from here has its own port and data, apart from an installed Lim.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release -p lim-server -p lim-desktop -p lim-cli
data="${XDG_DATA_HOME:-$HOME/.local/share}/lim-dev"
# The whole path, so that `make stop` can tell this build from an installed one.
exec "$PWD/target/release/lim" --data-dir "$data" --port 7341 "$@"
