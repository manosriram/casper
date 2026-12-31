.PHONY: help app drive dev build test test-real check install

# The GPUI app and the Tauri app share a database: never run both at once.

dev: node_modules ## Run the Tauri app with live reload
	pnpm tauri dev

# macOS takes the name and icon in the Dock and the app switcher from a bundle.
APP = target/debug/casper.app/Contents

app: ## Run the GPUI app
ifeq ($(shell uname),Darwin)
	cargo build -p casper-app
	mkdir -p $(APP)/MacOS $(APP)/Resources
	cp app/Info.plist $(APP)/
	cp app/assets/icon.icns $(APP)/Resources/
	ln -f target/debug/casper-app $(APP)/MacOS/casper
	$(APP)/MacOS/casper
else
	cargo run -p casper-app
endif

drive: ## Run the GPUI app in the background, taking the kit driver's commands on stdin
	GPUI_KIT_DRIVER=stdin cargo run -p casper-app --features gpui-kit/driver

build: node_modules ## Build casper.app (Tauri)
	pnpm tauri build --bundles app

# Inside Claude Code, CLAUDECODE would make the CLIs think they're nested.
test: ## Run the tests against the fake CLIs
	env -u CLAUDECODE cargo test -p casper-core -p casper-app

test-real: ## Run the tests that need the real CLIs, on your own accounts
	env -u CLAUDECODE cargo test -p casper-core -- --ignored

check: node_modules ## Type-check the UI and lint the backend
	pnpm vue-tsc --noEmit
	cargo clippy --workspace --all-targets -- -D warnings
	cd src-tauri && cargo clippy --all-targets -- -D warnings

install: build ## Copy casper.app (Tauri) to /Applications
	ditto target/release/bundle/macos/casper.app /Applications/casper.app

help: ## List these commands
	@awk -F ':.*## ' '/^[a-z-]+:.*## / { printf "%-10s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

node_modules: package.json pnpm-lock.yaml
	pnpm install
	@touch node_modules
