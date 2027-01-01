<p align="center">
  <img src="assets/icon-256.png" width="128" height="128" alt="Çilingir">
</p>

<h1 align="center">Çilingir</h1>

<p align="center">
  <b>Read and write NTFS disks on your Mac, from the menu bar.</b><br>
  Free and open source. No kernel extension, no macFUSE.
</p>

<p align="center">
  <a href="https://github.com/EnsPzr/cilingir/actions/workflows/ci.yml"><img src="https://github.com/EnsPzr/cilingir/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--2.0--or--later-blue" alt="GPL-2.0-or-later"></a>
</p>

<p align="center"><b>English</b> · <a href="docs/i18n/README.tr.md">Türkçe</a></p>

<p align="center">🇹🇷 Made in Türkiye</p>

> *Çilingir* (say “chi-lin-geer”) means “locksmith” in Turkish: it unlocks writing to NTFS disks.

## Why

macOS can read disks formatted by Windows (NTFS) but cannot write to them. This app
mounts them as writable when you plug them in.

<p align="center"><img src="assets/screenshot.png" alt="The menu bar panel with a writable disk and a read-only one" width="330"></p>

## Features

- **Automatic:** external NTFS disks are mounted as writable when you plug them in.
- **Menu bar panel:** free space, open in Finder, eject.
- **Erase as NTFS:** turn a whole external disk into an NTFS disk that Windows opens.
- **Careful:** a disk left hibernated by Windows, or not removed safely, is mounted read-only and the panel tells you why. Internal disks are never touched.
- **67 languages:** follows your system language; change it from the gear menu.
- **Offline:** opens no network port and makes no internet connection.

## Install

You need macOS 14 or later.

1. Install with [Homebrew](https://brew.sh):

   ```sh
   brew install --cask EnsPzr/tap/cilingir
   ```

   Or download `Cilingir.zip` from [Releases](https://github.com/EnsPzr/cilingir/releases), unzip it and move **Çilingir** to Applications.

   Then open it. macOS blocks it the first time because it is not signed with an Apple developer certificate: open **System Settings → Privacy & Security**, scroll down and click **Open Anyway**.
2. Click the disk icon in the menu bar, choose **Install service** and enter your administrator password.
3. Plug in an NTFS disk. macOS asks for **Full Disk Access** the first time: click **Open Settings**, drag "Cilingir Service", already selected in Finder, into the list and turn it on. The disk is then mounted by itself.

When you install a new version and update the service, remove "Cilingir Service" from that list and add it again: macOS ties the permission to the exact build.

To remove it: gear menu → **Remove service**, then delete the app.

### From source

With [Rust](https://rustup.rs) and the Xcode command line tools (`xcode-select --install`):

```sh
git clone https://github.com/EnsPzr/cilingir
cd cilingir
./build.sh          # creates dist/Çilingir.app
```

## What to know

- **New software.** It has been tested on disk images; experience with physical disks is still limited. Keep a backup of important data.
- **In Windows, always choose “Safely Remove” before unplugging.** Otherwise the disk may open here as read-only: you can copy files from it, but not write to it. Your files are not lost. To fix it, connect the disk to Windows, run `chkdsk X: /f` as administrator (X is the disk's letter) and remove it safely. The same happens when Windows was hibernated or shut down with Fast Startup; then turn off Fast Startup and shut Windows down fully.
- **On the Mac, always eject** before unplugging. Data reaches the disk about one second after it is written, and the NTFS journal is not used.
- File permissions (`chmod`, `chown`) are not stored on the disk.
- Log file: `/var/log/cilingir.log`

## How it works

A small root service watches for disks, opens the NTFS partition and hands it to an
unprivileged process. That process serves the files over NFSv3 on a private Unix socket,
which macOS mounts with its own NFS client.

| Folder | Contents |
|---|---|
| `src/` | Rust: NFS server (`nfs3.rs`), NTFS operations (`fs.rs`), device I/O (`macio.rs`), service (`daemon.rs`) |
| `vendor/`, `csrc/` | [libntfs-3g](https://github.com/tuxera/ntfs-3g) (C), which reads and writes the NTFS format, and a thin connector |
| `app/`, `locales/` | SwiftUI interface and its translations |
| `tests/` | Random-operation tests, edge cases, service test, an independent NTFS checker |

```sh
cargo test                            # unit tests
bash tests/paused.sh bash tests/run-fuzz.sh 1 15 # seed, seconds; result is also compared with Apple's NTFS driver
bash tests/edge.sh kill               # ro | hiber | unclean | full | perf | kill
python3 tests/daemon.py               # service, without root, on disk images
python3 tests/locales.py              # translations
```

To add a language, copy `locales/en.json`, translate it and run the last command.
Translations were written with AI; corrections are welcome.

## License

[GPL-2.0-or-later](LICENSE), required by libntfs-3g.
