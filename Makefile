# Some agent shells omit rustup's shims from PATH.
ifeq ($(shell command -v cargo),)
STABLE_BIN := $(firstword $(wildcard $(HOME)/.rustup/toolchains/stable-*/bin))
ifneq ($(STABLE_BIN),)
export PATH := $(STABLE_BIN):$(PATH)
endif
endif

.PHONY: next check
next:
	@cat docs/NEXT.md

check:
	env cargo fmt --all -- --check
	env cargo clippy --locked --workspace --all-targets -- -D warnings
	env cargo test --locked --workspace
	@if test -e .git; then git diff --check && git diff --cached --check; fi
