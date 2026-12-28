UNCOVERED := src.(main|menu|reveal|shell)\.rs

.PHONY: ready

lint test: ready

# The page that is built into the program, and the program that reads archives.
ready:
	cd ../window && npm ci --ignore-scripts --no-audit --no-fund && npx --no -- vite build
	cd .. && cargo build --release --locked --package twinecut
