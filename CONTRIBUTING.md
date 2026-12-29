# Contributing

Thank you for your interest. Anyone may open a pull request. The maintainer reads and tests each one and merges it when it is right. With one maintainer this can take some time.

By taking part you agree to the [Code of Conduct](CODE_OF_CONDUCT.md). Security problems go to [SECURITY.md](SECURITY.md), not to a public issue.

## Before you start

- **Small fix** (bug, text, test): open a pull request directly.
- **Big change** (new feature, new dependency, other protocol, anything that touches the security rules): open an issue first, so nobody works for nothing.
- Read [ARCHITECTURE.md](app/docs/ARCHITECTURE.md), above all the security rules. [INTERFACES.md](app/docs/INTERFACES.md) lists the functions between the parts.

## Branches

| Branch | Holds |
|---|---|
| `dev` | The current work. **Open your pull request against this branch** |
| `main` | Released code only |

## Setup

All commands below run in the folder `app`, if nothing else is said.

You need on both systems:

- Rust (stable, through [rustup](https://rustup.rs/)). Development used 1.101; the repository does not pin a version.
- Node.js 22.12 or newer (22 or 24).
- Google Chrome, only for the browser tests.

### Windows 11

1. Install the Visual Studio Build Tools with "Desktop development with C++" (this includes the Windows SDK).
2. Add the Linux target. The helper that runs inside the private Ubuntu is built on Windows, no Linux compiler is needed:
   ```
   rustup target add x86_64-unknown-linux-musl
   cargo build -p ps-guest --release --target x86_64-unknown-linux-musl --target-dir target/linux
   ```
   Without the helper everything still compiles, with a warning, but that build cannot install the private Ubuntu.
3. `npm --prefix ui ci`
4. Installer: `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-installer.ps1`. The result is in `target\release\bundle\nsis\`.

### Linux (Ubuntu 24.04)

1. Install the packages from the [Linux prerequisites of Tauri 2](https://v2.tauri.app/start/prerequisites/).
2. `rustup target add x86_64-unknown-linux-musl`
3. `cd ui && npm ci && npm run build && cd ..`
4. Package: `scripts/build-linux.sh`. The result is in `target/release/bundle/deb/`.

### Only the window

The window can run in a browser with example data, without the service:

```
cd ui
npm ci
npm run dev      # http://127.0.0.1:5317
```

## Tests

Please run what fits your change, and write in the pull request what you ran. New behaviour needs a test. A security rule always needs one.

| What | Command (in `app`) |
|---|---|
| Rules, command line, network, files | `cargo test -p ps-core -p ps-cli -p ps-net -p ps-files` |
| The whole service, several copies on one PC | `cargo test -p ps-daemon --features fake --test flows -- --test-threads=6` |
| Lints | `cargo clippy --workspace --all-targets --features ps-daemon/fake` |
| TypeScript types, after a change in `ps-core` | `cargo test -p ps-core export_bindings` |

| Window | Command (in `app/ui`) |
|---|---|
| Types | `npm run check` |
| Unit tests | `npm test` |
| Browser tests (about 12 minutes, starts its own server) | `npm run e2e` |

Good to know:

- `flows` runs jobs as normal local programs in test spaces. It does **not** test the walls between a job and the PC.
- Some tests are only for Windows (`flows`, `crates/cli/tests/cli.rs`, `crates/box/tests`). Making `flows` run on Linux too would be a great help.
- On Windows, test services can add firewall rules. `scripts/clean-firewall.ps1` removes only the rules of test copies. It asks for administrator permission once.
- `flows` has a long test with random accidents: `COREVOY_ROUNDS=200 cargo test -p ps-daemon --features fake --test flows -- --ignored --nocapture endurance`

### Tests that touch the real system

Tests marked `#[ignore]` do not run by themselves. Read the comment at the top of the file before you start one.

- **`crates/box/tests/real.rs`** works with real WSL. `install`, `walls`, `daily` and `forget` use the installed distribution `Corevoy`, which holds your real data if you use the app. `walls` also removes our nftables firewall table for a moment and tries single connections to your PC, your router and public addresses, to prove that they are blocked.
- **`real_ubuntu` in `crates/daemon/tests/flows.rs`** uses the same distribution. Do not run it at the same time as the tests above.
- **`whole_life` and `newer`** install and remove a distribution with a name of their own. Give them another name and an empty folder (in Git Bash):
  ```
  COREVOY_TEST_DISTRO=CorevoyLife LOCALAPPDATA=<empty folder> cargo test -p ps-box --features fake --test real -- --ignored --nocapture whole_life
  ```
- **`ui/tests/real`** clicks through the real window on Windows. `window.mjs` uses an instance of its own and never shares or installs. `two.mjs` installs a private Ubuntu with a test name and refuses to start with a normal build. The comments at the top say what they need.
- **`scripts/nat-test`** needs `sudo` and changes network settings. Run it only in a throw-away virtual machine, see its [README](app/scripts/nat-test/README.md).

`COREVOY_TEST_DISTRO` works **only in builds with the feature `fake`**. This is on purpose: nobody may point a released program at another distribution. It also means that a normal build ignores the name and works on the real `Corevoy` distribution. So never test installing or removing with a normal build on a PC where you use Corevoy.

A build with the feature `fake` has no walls around jobs. Never give it to users.

## Code rules

- **Do not run `cargo fmt`.** The code is not formatted with rustfmt, and a formatted file hides the real change. Follow the style of the code around you.
- No `unsafe`, except in small wrappers with a reason. No `unwrap` outside tests and proven constants.
- Input from another PC is hostile: limit its size before memory is taken, and check paths with `ps_files::path::check`.
- Never build a shell command from data. Use argument lists.
- Never write secrets, output or file contents to a log.
- Every long wait needs a timeout and a way to cancel.
- Visible text is simple, short English.
- New dependencies: well-known ones with a permissive licence (MIT, Apache-2.0, BSD, ISC, MPL-2.0). Run `python scripts/licences.py` in `app` afterwards: it renews `THIRD-PARTY-LICENSES.txt`.

### Protocol rule

PCs with different versions talk to each other, and the service talks to a helper that may be older. The messages are written with postcard, which **numbers** the variants of an enum. So:

- Add new variants only at the **end** of an enum. Never reorder or remove one.
- A new field in an existing message breaks older versions. Add a new variant instead.

This is about `crates/core/src/peer.rs` (PC to PC), `crates/guest/src/proto.rs` (service to helper) and every type they use.

## Pull requests

1. Make a branch from `dev`.
2. Keep one topic per pull request.
3. Say what changes and why. Say what you tested for real, what only with test spaces, and what not at all.
4. For a visible change, add a picture and a line in [CHANGELOG.md](CHANGELOG.md) under "Unreleased".
5. Sign off your commits (see below).

You are responsible for what you send, whatever tools you used to write it. Please understand every line.

## Sign-off (DCO)

Each commit needs a sign-off line. With it you confirm the [Developer Certificate of Origin](https://developercertificate.org/): you wrote the change, or you have the right to pass it on.

```
git commit -s
```

This adds `Signed-off-by: Your Name <your address>`. The line is public. GitHub can give you a no-reply address if you do not want to show your own.

## Licence of contributions

Your contribution is licensed under the [Apache License 2.0](LICENSE), the same licence as the project. You keep your copyright. There is no other agreement to sign.
