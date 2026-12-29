#!/usr/bin/env bash

publish:
	cargo publish --workspace --allow-dirty

publish-test:
	cargo publish --dry-run --workspace --no-verify --registry crates-io --allow-dirty

