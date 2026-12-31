# Corevoy

Corevoy is a desktop app for Windows and Linux. PCs that trust each other share their processor and memory. You start a command on your laptop, it runs on another PC that has room, and the output and the changed files come back.

[Website](https://muhammadtahirsundhu.github.io/corevoy/) | [Download](https://github.com/MuhammadTahirSundhu/corevoy/releases) | [Known risks](Known-risks.md) | [Contributing](CONTRIBUTING.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/pick-dark.webp">
  <img src="docs/pick-light.webp" alt="Choosing the PC where a command will run" width="720">
</picture>

## What it does

- Runs tests, builds, scripts and AI coding agents on another PC of yours, or of someone you trust.
- Sends only the changes of a project after the first time, and brings changed files back.
- Works in the same network. It also works between different networks, if you turn that on.
- Lets coding agents on your PC use the other PCs (Claude Code, Codex, Cursor, Antigravity, GitHub Copilot, Gemini CLI, opencode and others).
- Has a window and a command line program, `voy`.

What it does not do:

- It does not join several PCs into one faster PC. One command runs on one PC.
- It does not share graphics cards, and Docker does not work inside a job.
- Jobs always run on Linux, also when both PCs have Windows. Programs built there are Linux programs.

There is no account and no telemetry. The app does not update itself.

## State of the project

This is an early version (0.1.9), made by one person. Please read this part before you use it.

| Area | State |
|---|---|
| Automatic tests with test spaces | They cover pairing, jobs, files, lost connections and the window |
| Jobs in the real private Ubuntu | Tested for real on one PC: npm, Python, Git, builds, Postgres and Redis |
| Different networks | Tested in simulated networks only. Not tested between two real homes |
| A long job between two separate real PCs while the laptop sleeps | **Not tested yet** |
| Linux app | Tested in a virtual PC, not on a real one |
| Direct use of your own PCs (new in 0.1.9) | Tested between two virtual Linux PCs, **not yet between two real PCs** |
| Private Ubuntu on a second disk (new in 0.1.9) | **Not tested yet on a real second disk** |
| Code signing | The programs are not signed. Windows shows a warning |
| Security check | **No outside expert has checked it** |

Share only with people you trust. The owner of a PC can always read what runs on it, and a job runs on the PC of the person who shares. [Known-risks.md](Known-risks.md) lists the limits we know.

## Install

You need Windows 11, or Ubuntu 24.04 / Debian 13 or newer, 64 bit.

| | Get power | Give power |
|---|---|---|
| Administrator permission | Windows: no. Linux: to install the package | Once, for the first setup |
| Free disk space | A little | 15 GB. About 3 GB is used at first, 5 to 7 GB later |
| Memory | Any | 16 GB or more is good |

1. Download the file for your system from the [releases page](https://github.com/MuhammadTahirSundhu/corevoy/releases).
2. Windows: open the setup file. If Windows shows a blue warning, choose "More info", then "Run anyway".
3. Linux: `sudo apt install ./<file>.deb`

## First use

1. Install Corevoy on both PCs. Choose "Get power" on your laptop and "Give power" on the other PC.
2. Make an invite on one PC and type its 6-digit code on the other. Compare the three words on both screens, then approve. For a PC in another network, use the invite link instead.
3. Choose a project folder on the laptop and press Tests, or type a command.

On the command line:

```
voy pcs                    # which PCs give power now
voy run -- npm test        # run a command on the best PC
voy jobs                   # what is running
voy stop <job>
voy --help
```

Files that Git ignores, `.env` files and files that look like keys are not sent, unless you allow `.env` for a project. Because of that, install packages as a part of the command, for example `voy run -- bash -c "npm ci && npm test"`.

## How it works

```
window or voy  ->  service on your PC  ->  encrypted connection  ->  service on the other PC  ->  closed space
```

- **Connection.** The PCs talk directly over [iroh](https://www.iroh.computer/) (QUIC, encrypted from PC to PC). "Over the internet" is off until you turn it on. If no direct way exists then, the data goes through a public relay of another organization, which cannot read it.
- **Closed space.** On Windows, jobs run in a private Ubuntu (WSL2) that belongs to Corevoy. Your own WSL distributions are not touched. Each person gets an own Linux user and an own Podman container with limits for processor, memory, processes and disk. The home network of the sharing PC is blocked.
- **Files.** Changes come back with a three-way comparison. Old versions are kept. Files that start by themselves (hooks, editor settings, programs) wait until you approve them.

More in [app/docs/ARCHITECTURE.md](app/docs/ARCHITECTURE.md).

## Build and test

The code is Rust, with a Tauri 2 window in React and TypeScript. [CONTRIBUTING.md](CONTRIBUTING.md) has the full setup for Windows and Linux. The short form, from the folder `app`:

```
cargo test -p ps-core -p ps-cli -p ps-net -p ps-files
npm --prefix ui ci
npm --prefix ui test
```

## Contribute

Anyone may open a pull request. The maintainer checks each one before it is merged. Start with [CONTRIBUTING.md](CONTRIBUTING.md).

- Questions: [SUPPORT.md](SUPPORT.md)
- Security problems: [SECURITY.md](SECURITY.md), please not in a public issue
- Ideas for later: [ROADMAP.md](ROADMAP.md)
- How decisions are made: [GOVERNANCE.md](GOVERNANCE.md)
- Changes: [CHANGELOG.md](CHANGELOG.md)

## Licence

Created by [Muhammad Tahir Sundhu](https://github.com/MuhammadTahirSundhu). Copyright 2026 Muhammad Tahir Sundhu. Licensed under the [Apache License 2.0](LICENSE). See also [NOTICE](NOTICE). The licences of the parts it is built from are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt). The name and the logo: [TRADEMARK.md](TRADEMARK.md).
