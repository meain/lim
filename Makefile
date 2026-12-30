DATA := $(or $(XDG_DATA_HOME),$(HOME)/.local/share)/lim-dev
LOG := $(DATA)/app.log

.PHONY: build run stop restart test lint app

build:
	cargo build --release -p lim-server -p lim-desktop

run:
	./run.sh

# Lim.app and a disk image of it, in target/bundle.
app:
	./scripts/bundle

# Stops this checkout's app and server, including any agents mid-turn. An
# installed Lim.app is left alone.
RELEASE := ^$(CURDIR)/target/release
stop:
	-pkill -f '$(RELEASE)/lim( |$$)'
	-pkill -f '$(RELEASE)/lim-server( |$$)'
	while pgrep -f '$(RELEASE)/lim-server( |$$)' >/dev/null; do sleep 0.2; done

# Builds first, so a broken build leaves the running app alone.
# The app is detached so it outlives the terminal; output goes to $(LOG).
restart: build stop
	mkdir -p "$(DATA)"
	for v in $$(env | cut -d= -f1 | grep '^CLAUDE'); do unset $$v; done; \
	set -m; nohup ./run.sh >"$(LOG)" 2>&1 </dev/null &

test:
	cargo test --workspace

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
