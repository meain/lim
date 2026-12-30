#!/usr/bin/env bash
# Builds the server and the desktop app together, then starts the app.
# The app starts the server if none is running. Arguments go to the app.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release -p lim-server -p lim-desktop
exec target/release/lim "$@"
