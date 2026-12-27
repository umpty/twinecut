# Contributing

This project follows the [umpty handbook](https://github.com/umpty/handbook). Read `process.md` there before the first change.

```sh
make check
```

runs the lint, tests and audit of CI. `make fmt` formats. A change is ready when `make check` passes.

## Requirements

- Rust through [rustup](https://rustup.rs). The version comes from `rust-toolchain.toml`
- make, jq and git
- `make setup` installs the remaining tools

## Comparing with real programs

`compare/run.sh <twinecut for Linux>` packs an invented tree with the programs that people use, in a container, unpacks all of it and compares. CI does the same for every change, also with RAR, which only exists for x86-64. The archives in `crates/twinecut/tests/archives` were made this way.

## Deviations

- `.github/workflows/ci.yml` belongs to this project, because of the comparison, and with it `.github/dependabot.yml`.
- `unsafe` is only in `crates/twinecut-system`, in the modules for macOS and Windows.
- `UNCOVERED` in `project.mk` names the modules of the other systems. Each runs under test on its own system in CI. The coverage is counted on each system for itself.
