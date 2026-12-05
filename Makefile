.PHONY: all test install

all: test
	cargo build --release --locked

test:
	cargo test --locked

install:
	cargo install --locked --path .
