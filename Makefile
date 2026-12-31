.PHONY: dev build test check install

dev: node_modules ## Run the app with live reload
	pnpm tauri dev

build: node_modules ## Build casper.app
	pnpm tauri build --bundles app

test: ## Run the backend tests against the fake CLIs
	cargo test --manifest-path src-tauri/Cargo.toml

check: node_modules ## Type-check the UI and lint the backend
	pnpm vue-tsc --noEmit
	cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings

install: build ## Copy casper.app to /Applications
	ditto src-tauri/target/release/bundle/macos/casper.app /Applications/casper.app

node_modules: package.json pnpm-lock.yaml
	pnpm install
	@touch node_modules
