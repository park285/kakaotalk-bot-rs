SHELL := /bin/bash
unexport CDPATH

.PHONY: rust
rust:
	cargo fmt --all -- --check
	scripts/ci/python-runner.sh -- -I scripts/ci/cargo-clippy-gate.py .
	cargo test --workspace --locked

.PHONY: rust-features
rust-features:
	cargo test --locked --no-default-features
	cargo test --locked --no-default-features --features client
	cargo test --locked --no-default-features --features webhook
	cargo test --locked --no-default-features --features gateway
	cargo test --locked --no-default-features --features rustls
	cargo test --locked --no-default-features --features client,rustls
	cargo test --locked --no-default-features --features gateway,rustls
	cargo test --locked --no-default-features --features webhook,rustls
	cargo check --examples --locked

.PHONY: rust-audit
rust-audit:
	cargo audit -D warnings
	cargo deny --locked check -D warnings
