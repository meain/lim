DATA := $(or $(XDG_DATA_HOME),$(HOME)/.local/share)/lim-dev
LOG := $(DATA)/app.log

.PHONY: build run stop restart test lint app link

build:
	cargo build --release -p lim-server -p lim-desktop -p lim-cli

run:
	./run.sh

# Lim.app and a disk image of it, in target/bundle.
app:
	./scripts/bundle

# Links the bundle into /Applications, and puts `lim`, `lim-server` and
# `lim-cli` in ~/.local/bin. All point into target/bundle, so `make app` updates what they
# run. `lim` is a script: started through a symlink, the app would not know it
# is in a bundle.
APPLICATIONS ?= /Applications
BIN ?= $(HOME)/.local/bin
BUNDLE := $(CURDIR)/target/bundle/Lim.app
link: app
	@if [ -d "$(APPLICATIONS)/Lim.app" ] && [ ! -L "$(APPLICATIONS)/Lim.app" ]; then \
		echo "link: $(APPLICATIONS)/Lim.app is an installed copy; remove it first"; exit 1; fi
	ln -sfn "$(BUNDLE)" "$(APPLICATIONS)/Lim.app"
	mkdir -p "$(BIN)"
	rm -f "$(BIN)/lim"
	printf '#!/bin/sh\nexec "%s" "$$@"\n' "$(BUNDLE)/Contents/MacOS/lim" >"$(BIN)/lim"
	chmod +x "$(BIN)/lim"
	ln -sfn "$(BUNDLE)/Contents/MacOS/lim-server" "$(BIN)/lim-server"
	ln -sfn "$(BUNDLE)/Contents/MacOS/lim-cli" "$(BIN)/lim-cli"
	@ls -l "$(APPLICATIONS)/Lim.app" "$(BIN)/lim" "$(BIN)/lim-server" "$(BIN)/lim-cli"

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
