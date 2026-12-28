UNCOVERED := crates.twinecut-system.(tests|src.(windows|linux|services)\.rs)

.PHONY: setup-window check-window check-app bundle

setup: setup-window

setup-window:
	$(MAKE) -C window setup

VERSION ?= $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)

bundle:
	packaging/bundle.sh "$(VERSION)"

check: check-window check-app

check-window:
	$(MAKE) -C window check

check-app:
	$(MAKE) -C app check
