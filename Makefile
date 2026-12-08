SHELL := /bin/bash
unexport CDPATH

.PHONY: rust
rust:
	cargo fmt --all -- --check
	scripts/ci/python-runner.sh -- -I scripts/ci/cargo-clippy-gate.py .
	cargo test --workspace --locked

.PHONY: rust-features
rust-features:
	cargo test -p kakaotalk-bot --locked --no-default-features
	cargo test -p kakaotalk-bot --locked --no-default-features --features client
	cargo test -p kakaotalk-bot --locked --no-default-features --features webhook
	cargo test -p kakaotalk-bot --locked --no-default-features --features gateway
	cargo test -p kakaotalk-bot --locked --no-default-features --features rustls
	cargo test -p kakaotalk-bot --locked --no-default-features --features client,rustls
	cargo test -p kakaotalk-bot --locked --no-default-features --features gateway,rustls
	cargo test -p kakaotalk-bot --locked --no-default-features --features webhook,rustls
	cargo test -p kakaotalk-bot-runtime --locked --no-default-features
	cargo test -p kakaotalk-bot-runtime --locked --no-default-features --features client,rustls
	cargo test -p kakaotalk-bot-runtime --locked --no-default-features --features webhook
	cargo test -p kakaotalk-bot-runtime --locked --no-default-features --features gateway,rustls
	cargo test -p kakaotalk-bot-framework --locked --no-default-features
	cargo test -p kakaotalk-bot-framework --locked --no-default-features --features client,rustls
	cargo test -p kakaotalk-bot-framework --locked --no-default-features --features webhook
	cargo test -p kakaotalk-bot-framework --locked --no-default-features --features gateway,rustls
	cargo test -p kakaotalk-bot-framework --locked --no-default-features --features macros
	cargo test -p kakaotalk-bot-macros --locked
	cargo test -p kakaotalk-bot-test --locked --no-default-features
	cargo test -p kakaotalk-bot-test --locked --no-default-features --features webhook
	cargo test -p kakaotalk-bot-test --locked --no-default-features --features gateway
	cargo test -p kakaotalk-bot-test --locked --no-default-features --features client,rustls
	cargo check --workspace --examples --locked

.PHONY: rust-audit
rust-audit:
	cargo audit -D warnings
	cargo deny --locked check -D warnings
