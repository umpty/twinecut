# Which code reads the archives

## Situation

The program has to read zip, 7z, rar, tar, iso and eight compressions, from strangers, on three systems. The candidates were libarchive and libraries in Rust.

## Decision

Rust for all of it:

| Part | What |
|---|---|
| zip, iso, bz2, Z | our own code, in `crates/twinecut-core/src/read` |
| 7z | `sevenz-rust2` |
| rar | `rar-reader`, a port of the two readers of libarchive |
| tar | the crate `tar` |
| Compressions | `flate2` with `zlib-rs`, `lzma-rust2`, `ruzstd`, `lz4_flex`, `ppmd-rust`, `deflate64` |

## Reasons

- libarchive cannot open a 7z or rar with a password, reads no zip in parts and gives no way to add that.
- One program without C builds for eight targets with one compiler. That is what lets one file run on every Linux.
- A fault in Rust code ends the reading process. In C it is a chance to take it over. The process has no rights either way: this is the second wall, not the first.
- The crate `zip` shows the last of two files with the same name and hides the first. It cannot read parts. It had nine reports of security problems in unpacking, which we do not use, so little of it would remain.

- bzip2 is our own code because every library for it is the original or a port of it, under a license that is not on our list, or too young to trust.

## Licenses of the code for rar

- The source of unrar forbids using it to make a program that packs RAR. That is not a free license, so nothing here depends on it, and nobody here has read it. This rules out the crate `unrar`, and 7-Zip.
- The crate `rars` reads more than `rar-reader` does. The specification behind it says that it comes in part from taking apart the programs of RARLAB. Our handbook does not allow code from such a source.
- `rar-reader` is a port of BSD code and lists where every file came from. What libarchive does not read, it does not read either. The [brief](../brief.md#what-it-does-not-read) says what that is.

## Price

`ruzstd` takes about twice as long as the C library, old solid archives of RAR 4 are refused, and so is a 7z that is compressed with bzip2, for which `sevenz-rust2` only takes the original library.
