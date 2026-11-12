# What CI runs. `just check` is the whole gate.

default: check

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all -- --check

lint:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# The end-to-end tests run real cores from the dispatch-core checkout next to
# this one; build its binary first.
core-bin:
    cargo build --manifest-path ../dispatch-core/Cargo.toml --bin dispatch-core

test: core-bin
    cargo test --workspace --locked

check: fmt-check lint test

# Run a server on 127.0.0.1:8787 with the dev sign-in and data in ./data.
dev:
    DATA_DIR=data BIND=127.0.0.1 PORT=8787 PUBLIC_URL=http://127.0.0.1:8787 DISPATCH_DEV_LOGIN=1 cargo run -- serve
