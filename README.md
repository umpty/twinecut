<img src=".github/logo.svg" width="72" height="72" alt="">

# twinecut

Unpacks zip, rar, 7z, tar and iso archives with a double click, and packs zip and 7z. It reads archives in a process without rights.

## Install and update

The application, with the command in it:

| System | Package | |
|---|---|---|
| macOS 11 or newer | `.dmg` | Drag twinecut to Applications |
| Windows 10 or newer | `twinecut-app-*.zip` | Unpack it where it can stay |
| Debian, Ubuntu | `.deb` | `sudo apt install ./twinecut-*.deb` |
| Fedora | `.rpm` | `sudo dnf install ./twinecut-*.rpm` |

An update is the next package, installed the same way. The packages are not signed by Apple or Microsoft. macOS refuses the first start of a file from a browser: open System Settings, Privacy & Security, and click Open Anyway. Windows shows a warning: click More info, then Run anyway.

twinecut does not take over any kind of file. To open archives with it:

- macOS: select an archive, press ⌘I, choose twinecut under Open with and click Change All.
- Windows: right click an archive, choose Open with, Choose another app, and find `twinecut-window.exe`.
- Linux: `xdg-mime default twinecut.desktop application/zip application/x-7z-compressed application/vnd.rar`.

Only the command, on Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- twinecut
```

Windows:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/umpty/install/main/install.ps1))) -Name twinecut
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/twinecut` and `brew upgrade`.

## Usage

A double click unpacks an archive next to itself. A window only comes when it takes longer than a moment, or when there is something to answer or to read: a password, two ways to read the names, damage, something left out.

Open the application itself to look inside an archive and take out one file, to unpack several, and for the settings. Archives can be dropped on the window.

**Pack** makes a zip or a 7z, with a name and a place of your choice and with a password if you want. Files and folders that are dropped on the window are there to be packed as well. The archive is read back and compared before it gets its name. The menus have it too:

- macOS: right click in Finder, Services, Pack with twinecut.
- Windows: right click in Explorer, Pack with twinecut, after you switch it on in Settings. Windows 11 has it under Show more options.
- Linux: right click in the file managers of KDE and Cinnamon. GNOME needs the package `python3-nautilus`.

### In a terminal

```sh
twinecut unpack photos.zip
```

```
/home/kim/Downloads/photos
```

A single file or folder in the archive is put next to it. More than one gets a folder with the name of the archive. Nothing that exists is ever replaced: the new one is called `photos 2`.

```sh
twinecut list photos.zip
twinecut test photos.zip
twinecut unpack --only docs/manual.pdf --to ~/Desktop release.tar.gz
twinecut unpack --password-file secret.txt backup.7z.001
```

```sh
twinecut pack photos
twinecut pack --output backup.7z --password notes letters
```

`pack` makes a zip or a 7z, reads it back and compares it before it gets its name. Extended attributes and owners do not go in.

`twinecut help unpack` describes every option, the JSON output and the exit codes. `twinecut completions <shell>` prints a completion script and `twinecut man` the manual page.

### What it reads

| | |
|---|---|
| zip | Also with a password, in parts (`.z01`, `.zip.001`), larger than 4 GB, and compressed with deflate64, bzip2, lzma, xz, zstd or ppmd |
| 7z | Also with a password, with encrypted names and in parts. Not with bzip2 in it |
| rar | RAR 3 to 5, also with a password, with encrypted names, solid, in parts and as a program that unpacks itself. **Not** what RAR 2 compressed, and not what RAR 7 compresses with its new method for large dictionaries |
| tar | Plain, or in gz, bz2, xz, zst, lz, lz4, lzma or Z |
| iso | ISO 9660 with the names of Joliet and Rock Ridge. Not UDF |
| gz, bz2, xz, zst, lz, lz4, lzma, Z | A single compressed file |

What it cannot read it names, and the exit code is 1.

### What reads the archive can do nothing else

The bytes of a stranger are read by a process of its own. It cannot open a file, reach the network, start a program or use more than 4 GiB of memory. It gets the archive over one pipe and tells the names and contents over another. The process that writes the files checks every name again. How the rights are taken away depends on the system:

| | |
|---|---|
| Linux | seccomp, and Landlock where the kernel has it |
| macOS | the sandbox of the system |
| Windows | an AppContainer without capabilities. It can still read what Windows shows to every application, such as its own system folder |

When this does not work, twinecut reads nothing.

### What comes out

- Permissions, times, links and extended attributes are kept where the archive has them and the system knows them. Owners, access control lists and the bits that give a program the rights of its owner are not.
- When the archive was marked as a download, on macOS or Windows, everything in it is marked too.
- A name in an old character set is recognised. When two are equally likely, twinecut asks, or stops in a script and says how to choose.
- Names that Windows does not take, such as `con.txt` or `what?`, are changed there, and the output says so.
- Left out and named, with exit code 1: paths that lead out of the folder, links that point out of it, and devices. On Windows also links, when the user may not create them.
- A damaged archive leaves nothing behind. `--keep-damaged` keeps what could be read, in a folder that says that it is damaged. A cut off rar gives the files that are whole, but a rar 4 that is cut inside a header, and a rar in parts of which one is cut, can give fewer. A zip without its end gives nothing, because its list of files is there.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
