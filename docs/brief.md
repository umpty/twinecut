# Brief

| Field | Value |
|---|---|
| Size | application |
| Blueprint | [desktop-app.md](https://github.com/umpty/handbook/blob/main/blueprints/desktop-app.md) and [cli.md](https://github.com/umpty/handbook/blob/main/blueprints/cli.md) |
| Stack | rust, and ts for the window |
| Owner | ssl |

## Problem

Somebody sends a rar, a 7z in five parts or a zip with Japanese names. What comes with the system opens some of them, shows the names as rubbish, or spreads two hundred files over the desktop. The programs that open everything parse the bytes of strangers with C and C++ and with all the rights of the user: every one of them had holes through which an archive could write outside of its folder or run code.

## Users

Everybody who gets files from others, on macOS, Linux and Windows. They double click and want the files, without a question when none is needed. And people who do the same in a script.

## Prior art

The three commands were run in a Debian container, with an existing file beside the archive and nobody to answer questions. The applications were judged from their pages and their issues.

| Tool | Used or read | Gets right | Gets wrong | We take |
|---|---|---|---|---|
| 7-Zip 25.01 (LGPL, with a restriction for RAR) | Used | Reads nearly everything, fast. Parts, passwords, no way out of the folder | Spreads files over the folder. A name with `../` is quietly changed, with exit code 0. A tar.gz takes two steps. Japanese names are rubbish. Leaves half files | The formats as the measure |
| unar 1.10.8, the command of The Unarchiver (LGPL) | Used | Japanese names, a folder only when it is needed, never replaces a file | A tar.zst fails and tar.lz too. `../` becomes a folder `__Parent__`, with exit code 0. Leaves half files under their real name | The folder rule |
| bsdtar 3.7.4, libarchive (BSD) | Used | Many formats, a good library, refuses `../` | Replaces files that exist. Japanese names are rubbish. No zip in parts, no 7z with a password | How it reads RAR, through a port of it |
| Keka, MacPacker, PeaZip, WinRAR | Read | A look inside, making archives, menus of the system | Each for one or two systems, or paid. They call one of the above with all the rights of the user | A look inside, one file taken out |

What their users report most, and what is a rule with a test here: names in the wrong character set, a password that is right but refused, parts that are not found, files that lose the mark of a download, attributes that disappear, an error that looks like success.

## What makes this one worth using

1. What reads an archive cannot do anything else. It runs in a process of its own that cannot open a file, reach the network or start a program, on all three systems. It gets the bytes over a pipe and gives back names and content. Another process, which believes nothing of it, writes the files.
2. It never replaces a file, never leaves half a result, and never says that something is whole when it did not check. A damaged archive leaves nothing behind unless that is asked for, and then the damaged files say so in their names.
3. Names in old character sets come out right. It asks only when two readings are equally likely.
4. The same on macOS, Linux and Windows, from one program without anything to install beside it.

## Stack

Rust, because it parses untrusted bytes, has to be fast and has to run on three systems as one file ([stack.md](https://github.com/umpty/handbook/blob/main/stack.md), step 3). The window is a web view with TypeScript, which the blueprint advises for a small interface like this one.

Everything that reads archives is Rust, without a line of C. That was the choice against libarchive, which reads the same formats: see [decisions/0001-readers.md](decisions/0001-readers.md).

## Scope

In this order, each a slice that works by itself:

1. The command and the core on three systems: unpack, list, test. zip, 7z, rar, tar with gz, bz2, xz, zst, lz, lz4, lzma and Z, iso, and single compressed files. Passwords for zip, 7z and rar. Parts. Character sets.
2. The application: double click, progress, questions, a look inside, taking out one file.
3. Making a zip or a 7z: from the command, the window, and the menus of Finder, Explorer and the file managers of Linux.

## Non goals

- Changing an archive that exists.
- Formats that nobody sends any more: ace, arj, sit, lha.
- Making rar, which its owner does not allow.
- Dragging a file out of the window. Take out puts it next to the archive or where you say.
- Mounting discs, and discs with UDF only.
- Repairing with recovery records.

## What it does not read

It says so by name when it meets one of these:

- RAR: the compression of RAR 2 and older, and that of RAR 7.
- zip: shrink, reduce and implode of the years before 1993, and the encryption of PKWARE.
- 7z: bzip2, which 7-Zip only uses when it is told to, and brotli, zstd and lz4, which it does not write.

## Updates

In the README. The command is installed by the installer of umpty or Homebrew and updated the same way. The command stores nothing between runs, and the application its four switches.

## Budgets

| Budget | Target | Measured by |
|---|---|---|
| Unpack an archive of one small file, whole command | 60 ms | `compare/speed.sh` |
| zip of 200 MB source code, against `unzip` | not slower | `compare/speed.sh` |
| tar.gz, against `tar` | not slower than 1.5 times | `compare/speed.sh` |
| Memory of both processes together, except for what a dictionary takes | 30 MB | `compare/speed.sh` |
| Size of the command | 6 MB | the release archive |

## Entry points

In [architecture.md](architecture.md#threats).

## Deviations

- No `--dry-run`. Unpacking changes nothing that exists, and `list` and `test` tell the rest.

## Done

- Everything that `compare/make.sh` makes comes out the same, on a worker, with the released program.
- The hostile archives in the tests write nothing outside of the folder on any system, and each test fails when its check is taken out.
- An hour of fuzzing per format finds nothing.
- The budgets hold.
