<img src=".github/logo.svg" width="72" height="72" alt="">

# twinecut

Unpacks zip, rar, 7z, tar and iso archives with a double click, and reads them in a process without rights.

Not released yet.

## Install and update

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- twinecut
```

Windows:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/umpty/install/main/install.ps1))) -Name twinecut
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/twinecut` and `brew upgrade`.

## Usage

```sh
twinecut
```

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
