.PHONY: help dev drive build package test test-real check install

# Packaging needs `cargo install cargo-packager --version 0.11.8 --locked`. Its settings are in app/Cargo.toml.

dev: ## Run casper, with its own database
ifeq ($(shell uname),Darwin)
	cargo build -p casper
	# macOS takes the name and icon in the Dock and the app switcher from a bundle.
	cargo packager -p casper -f app
	# Not the installed app's, or macOS would take one for the other.
	plutil -replace CFBundleIdentifier -string com.manosriram.casper.dev target/debug/casper.app/Contents/Info.plist
	codesign --force --sign - target/debug/casper.app
	target/debug/casper.app/Contents/MacOS/casper
else
	cargo run -p casper
endif

drive: ## Run casper in the background, taking the kit driver's commands on stdin
	GPUI_KIT_DRIVER=stdin cargo run -p casper --features gpui-kit/driver

build: ## Build casper.app
	cargo build --release -p casper
	cargo packager --release -p casper -f app

package: ## Build what this system installs: .app and .dmg, or .deb and .AppImage
	cargo build --release -p casper
	cargo packager --release -p casper

# Inside Claude Code, CLAUDECODE would make the CLIs think they're nested.
test: ## Run the tests against the fake CLIs
	env -u CLAUDECODE cargo test --workspace

test-real: ## Run the tests that need the real CLIs, on your own accounts
	env -u CLAUDECODE cargo test -p casper-core -- --ignored

check: ## Lint
	cargo clippy --workspace --all-targets -- -D warnings

install: build ## Copy casper.app to /Applications
	ditto target/release/casper.app /Applications/casper.app

help: ## List these commands
	@awk -F ':.*## ' '/^[a-z-]+:.*## / { printf "%-10s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)
