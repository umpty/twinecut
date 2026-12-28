# Architecture

## Context

The program gets the path of an archive from a person or a script and writes files next to it. It talks to nobody else and opens no network connection.

## Components

| Component | Responsible for | May depend on |
|---|---|---|
| `twinecut-core`, `read` | The formats. Runs in the process without rights. Asks for bytes, tells items and content | `model`, `wire` |
| `twinecut-core`, `wire` | The messages between the two processes, with a limit on everything | `model` |
| `twinecut-core`, `archive` | Finds the parts, starts the reading process, answers its requests, decides what is taken | everything in the core except `read` |
| `twinecut-core`, `place` | Writes: the hidden folder, names, links, attributes, the mark of a download | `names`, `mark` |
| `twinecut-core`, `pack` | Makes zip and 7z. Runs with the rights of the user, because what goes in belongs to the user. Lets `archive` read the result back | `archive`, `names` |
| `twinecut-core`, `charset` | Guesses the character set of names | |
| `twinecut-system` | Starting a process without rights, free space, renaming without replacing. The only crate with `unsafe` | |
| `app` | The application, a workspace of its own because of the libraries it needs. `jobs` runs the archives, `inside` holds what one is made of, `bundle` what was chosen to be packed, `menu` the entry of Explorer, `shell` connects both to the window and the system | `twinecut-core` |
| `window` | What the window shows, in TypeScript. Gets states and sends answers, and knows no path except of the archive that it asks a password for | |
| `twinecut` | The command. Started with one secret word it is the reading process itself | `twinecut-core` |

## Concurrency

Two processes and two pipes for every archive. The reading process only speaks, and waits only after it asked for bytes, so the two never wait for each other. One thread does the work on each side. On macOS one more thread looks fifty times a second how much memory the reading process uses, because the system has no limit for it.

## Data

The command stores nothing between runs. The application keeps the four switches of its settings in `choices.json`, in the folder that the system has for that. While an archive is unpacked there is a folder `.twinecut-` with a random name next to where the result will be. It is removed when anything goes wrong. Only `kill -9` or a power failure leaves it behind.

## Flows

Unpacking:

1. Find all parts from the name of one. Open them. Read the mark of a download.
2. Let the reading process list the items when the format has a list. Guess the character set, add up the sizes, and ask or refuse when something is unclear, too large or does not fit.
3. Make the hidden folder, private to the user.
4. Let a new reading process tell the items with their content, and write them. Folders and files only: a link is remembered, nothing is ever written through one.
5. When every checksum was right, create the links that stay inside, then the times and permissions of folders, from the inside out.
6. Give the one thing at the top its own name, or the folder the name of the archive. The system does this in one step and refuses a name that is taken. Then the next number is tried.

Packing:

1. Walk over the files and folders, without following links. Anything that cannot be read ends it here.
2. Write the archive under a hidden name in the folder where it will be.
3. Let the reading process read it back, and compare the number of files and bytes. The reader compares every checksum.
4. Give it its name, which never replaces anything.

## Threats

| Asset | Entry point | Trust boundary | Threat | Defence |
|---|---|---|---|---|
| Everything the user can read, write and run | The bytes of an archive | The pipes of the reading process | A fault in a reader runs code of the archive | The process has no rights, see below. The readers are memory safe Rust without `unsafe` of our own, and are fuzzed |
| Files outside of the folder | Names and links | `names` and `place` in the writing process | `../`, absolute paths, drives, writing through a link, a link that leads out | A name with `..` is left out. Links are created last. A link may only go up at its start, and not further than it is deep, so it cannot leave by way of another link |
| The registry of Windows | A switch in the settings | `menu` | Changing it without being asked | Two keys of the user, written when the switch is put on and removed when it is put off |
| Files that exist | Names | `place`, `pack` | Replacing them | Files are only created, never opened. The last step refuses a name that is taken |
| The disk | Sizes | `archive` and `place` | A bomb | The sizes in the list have to fit first. A tenth of the free space, at most 1 GiB, always stays free. More than 8 GiB at more than 200 times the size, or more than a million items, needs a yes. Files of a zip that share bytes are refused |
| Memory | Dictionaries, long names | The system | Using all of it | 4 GiB for the reading process, enforced by the system, on macOS by looking |
| Trust in a download | The mark of the archive | `mark` | A program from the internet that starts without a question | The mark is put on every file before its content |
| The user | Names | Every output | A name that hides its ending or writes on the terminal | One function shows names, and replaces what is invisible |
| What the application may do | Names in the window | The messages of the window | A name that becomes part of the page | Names are only ever set as text. The page has a strict policy, loads nothing from anywhere, and can only send the messages in `shell` |
| Passwords | The person | | Leaking | Read from a file, the environment or the terminal, never from an option. Sent over the pipe, never printed |

What the reading process cannot do, and by which means:

| System | Means | What remains |
|---|---|---|
| Linux | seccomp: reading and writing open files, memory, time and ending. Landlock besides, on kernels that have it | Its two pipes |
| macOS | The sandbox of the system, started with `sandbox-exec`: nothing except its own program file and the root of the disk, which the loader needs. Then a limit of three open files | Its two pipes. Asking whether a file exists is refused as well |
| Windows | An AppContainer without capabilities in a job with one process | Reading what Windows shows to every application, such as its own folder. It can make a socket, but nothing gets out of it: the tests listen |

On every system the process checks this itself before it reads a byte, and ends when it still has a right that it should not have. `sandbox-exec` is marked as outdated by Apple, without a successor for programs like this one. If it disappears, twinecut stops with an error instead of reading without it.

The application reads archives with the `twinecut` that lies next to it. The process of the web view is that of the system and never gets the content of an archive, only names.

Out of scope: other programs of the same user that change the hidden folder while it is written, and faults in the kernel.

## Constraints

macOS 11, Linux with kernel 3.17, Windows 10. The reference machine is a worker of GitHub, `ubuntu-latest`. The application needs WebKitGTK 4.1 on Linux, and on Windows the WebView2 that is part of Windows 11 and of current versions of Windows 10. The budgets are in the [brief](brief.md#budgets).
