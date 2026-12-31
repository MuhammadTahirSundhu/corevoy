# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/). Before 1.0, versions can still change how PCs talk to each other. If they do, it is written here.

## [Unreleased]

## [0.1.9] - 2026-12-31

There is no public 0.1.8: its choice of the disk is in this version.

### Added
- Direct use of your own PCs: open a terminal, run a command, look at files and copy single files on another PC of yours, without a private space and without limits, like SSH. It is off at first and is turned on at the PC that will be used, for one PC at a time. It works only between your own PCs, never for the PC of another person.
- While a PC is used directly, it says so and offers "Stop". Both PCs write every terminal, command and file into the history. AI agents need a permission of their own, which is off at first.
- `voy direct PC` for the command line, and `run_direct` for AI agents. Both PCs need this version.
- Windows: when the PC has more than one disk, the setup asks on which one the private Ubuntu goes. The disk with the most free space is suggested. The choice is made once: Corevoy never moves a finished Ubuntu.
- If that disk is not connected or still locked, the Give power page says so and offers "Look again". Nothing is deleted, and no second Ubuntu is made.

### Fixed
- A download of Ubuntu that gets stuck reconnects by itself and continues where it stopped.

### Changed
- The checks for free space, the disk view and the clean-up look at the disk with the private Ubuntu, not always at C:.

### Known limits
- Direct use was tried between two virtual Linux PCs. Between Windows PCs it was tested only with two services on one PC, not yet between two real PCs.
- The choice of the disk was not tested yet on a PC with a real second disk.

## [0.1.7] - 2026-12-31

### Changed
- Several people on one PC: somebody new does not wait until all jobs of the first person are finished. Processor time is divided by the "Fair" setting, and free memory goes in turns. Alone on a PC you still get everything that is lent.
- A waiting job says whose turn is next, not only "All PCs are busy".
- For this the PC that gives power needs 0.1.7. PCs that only use it should have it too: an older one gets its processor part, but is not in the queue for memory.

### Fixed
- With several PCs in a group, a waiting job could show the reason of a PC that never lends instead of the one that is only paused or in use.

## [0.1.6] - 2026-12-31

### Fixed
- Linux: jobs did not start on Ubuntu 26.04 ("Permission denied"). Its security rule for `pasta` allows only another folder; Corevoy now uses that one. No security rule is changed.
- When a space cannot be started, the real reason is shown instead of "All PCs are busy", and Corevoy stops after three failed tries.

## [0.1.5] - 2026-12-29

First public version. It works the same as the private version 0.1.4.

### Added
- The source code is open, under the Apache License 2.0.
- Documents for contributors and users: contributing, security, governance, support, roadmap.

### Changed
- New owner name in the app, the installer and the website.
- The website moved to GitHub Pages.

### Known limits
- The programs are not code-signed.
- A long job between two separate real PCs with a sleeping laptop, and connections between two real homes, were not tested yet.
- See [Known-risks.md](Known-risks.md).

## Earlier private versions

These versions were not published.

### 0.1.4 - 2026-12-28
- One agreement per PC before the first project or sign-in goes there.
- Postgres (with pgvector) and Redis for tests, empty each time or kept under a name.
- Packages stay in the space between jobs.
- A web page of a program on the other PC opens on `localhost`.
- "Over the internet" shows the delay, and why it is off.
- Receipts for jobs, and "Go on" for an ended AI agent.
- The private Ubuntu updates itself. The setup checks for 15 GB of free disk space.

### 0.1.3 - 2026-12-27
- App for Linux.
- PCs in different networks.
- Coding agents on the PC can use the other PCs.
- Charts.

### 0.1.0 to 0.1.2 - 2026-12-26
- First versions for Windows: pairing, groups, jobs in a private Ubuntu, files with versions and review, limits for sharing, log, window and command line.

[Unreleased]: https://github.com/MuhammadTahirSundhu/corevoy/compare/v0.1.9...dev
[0.1.9]: https://github.com/MuhammadTahirSundhu/corevoy/releases/tag/v0.1.9
[0.1.7]: https://github.com/MuhammadTahirSundhu/corevoy/releases/tag/v0.1.7
[0.1.6]: https://github.com/MuhammadTahirSundhu/corevoy/releases/tag/v0.1.6
[0.1.5]: https://github.com/MuhammadTahirSundhu/corevoy/releases/tag/v0.1.5
