# Contributing

This project follows the [umpty handbook](https://github.com/umpty/handbook). Read `process.md` there before the first change.

```sh
make check
```

runs the lint, tests and audit of CI. `make fmt` formats. A change is ready when `make check` passes.

## Requirements

- Rust through [rustup](https://rustup.rs). The version comes from `rust-toolchain.toml`
- Node, in the version of `window/.node-version`
- make, jq and git
- On Linux the packages `libwebkit2gtk-4.1-dev` and `libgtk-3-dev` for the application
- `make setup` installs the remaining tools

## Comparing with real programs

`compare/run.sh <twinecut for Linux>` packs an invented tree with the programs that people use, in a container, unpacks all of it and compares. CI does the same for every change, also with RAR, which only exists for x86-64. The archives in `crates/twinecut/tests/archives` were made this way.

## The application

`make -C window dev` shows the window in a browser. `make bundle` builds the packages for the system it runs on into `dist`. On Linux it needs Docker, so that the packages also run on older systems.

`live/run.sh dist <folder>` installs a package, opens archives with it and keeps pictures of its windows. It only runs on a worker or in a container.

A release changes the version in `Cargo.toml` and in `app/Cargo.toml`.

## Deviations

- `crates/twinecut-rar` is a changed copy of a crate of somebody else. It keeps its style and has lints of its own, and its `NOTICE` names every change. `.github/shipped.sh` belongs to this project, so that the license of the copy ships as well.

- `app` is not in the workspace, because the command has to build without the libraries of a desktop. It has copies of `Makefile`, `clippy.toml`, `deny.toml` and `rust-toolchain.toml`.
- `app/deny.toml` ignores one advisory about a crate that is never built. The reason stands next to it.

- `.github/workflows/ci.yml` belongs to this project, because of the comparison, and with it `.github/dependabot.yml`.
- `unsafe` is only in `crates/twinecut-system`, in the modules for macOS and Windows.
- `UNCOVERED` in `project.mk` names the modules of the other systems. Each runs under test on its own system in CI. The coverage is counted on each system for itself.
