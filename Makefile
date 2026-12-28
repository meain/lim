NIX := nix develop -c
DATA := $(or $(XDG_DATA_HOME),$(HOME)/.local/share)/lim
LOG := $(DATA)/app.log

.PHONY: build run stop restart test lint

build:
	$(NIX) cargo build --release -p lim-server -p lim-desktop

run:
	./run.sh

# Stops the app and the server, including any agents mid-turn.
stop:
	-pkill -x lim
	-pkill -x lim-server
	while pgrep -x lim-server >/dev/null; do sleep 0.2; done

# Builds first, so a broken build leaves the running app alone.
# The app is detached so it outlives the terminal; output goes to $(LOG).
restart: build stop
	mkdir -p "$(DATA)"
	for v in $$(env | cut -d= -f1 | grep '^CLAUDE'); do unset $$v; done; \
	set -m; nohup ./run.sh >"$(LOG)" 2>&1 </dev/null &

test:
	$(NIX) cargo test --workspace

lint:
	$(NIX) cargo fmt --all --check
	$(NIX) cargo clippy --workspace --all-targets -- -D warnings
