# Architecture

PCs that trust each other lend each other computing power. This page explains the parts, the way of the data, and the rules that every change must keep. The function names between the parts are in [INTERFACES.md](INTERFACES.md).

Words used here: the **user** gets power, the **sharer** gives it. A **space** is the closed place on the sharer's PC where the jobs of one person run.

## Names

| What | Name |
|---|---|
| Window | `corevoy` (`corevoy.exe`) |
| Service, also called daemon | `corevoy-service` |
| Command line | `voy` |
| Private Ubuntu on Windows (WSL2) | distribution `Corevoy`, helper in `/opt/corevoy` |
| Data on Windows | `%LOCALAPPDATA%\Corevoy\<instance>` |
| Links | `corevoy://` |

The crates are named `ps-...` for historical reasons.

## Parts

| Part | Job |
|---|---|
| `crates/core` | Types, trust rules, sharing policy, audit chain, the three words. No input or output |
| `crates/files` | List of files, content by hash, three-way joining, versions, review rules |
| `crates/metrics` | Facts and live numbers of the PC, Windows and Linux |
| `crates/cli` (`voy`) | Command line, hook for Claude Code, access for coding agents (MCP) |
| `crates/guest` (`ps-guest`, Linux, static) | Helper with root rights inside the private Ubuntu, or on a Linux PC: spaces, limits, firewall, jobs |
| `crates/box` | Installs and removes the place for spaces and talks to the helper. Has a fake for tests |
| `crates/net` | iroh endpoint, pairing, requests between PCs, tunnels |
| `crates/daemon` (`corevoy-service`) | Joins all parts: state, choice of the PC, automatic limit, alerts, local API |
| `ui`, `src-tauri` | The window |

The types in `crates/core/src/{types,trust,peer,audit,api,traits}.rs` are the contract between the parts. Keep changes there small and additive.

## The way of a job

```
window / voy
  -> local pipe or socket
  -> service of the user
  -> iroh stream (encrypted, both keys checked)
  -> service of the sharer
  -> helper ps-guest
  -> container of that user
```

- **Windows.** The service starts the helper with `wsl.exe -d Corevoy` and talks to it over stdin and stdout. Nothing of ours runs as administrator. Only the first installation of WSL can ask for permission.
- **Linux.** The helper is installed at `/usr/lib/corevoy/ps-guest` and is reached through the socket `/run/corevoy-door.sock`. Turning on sharing asks for permission once.
- The service runs as the normal user.
- `--instance` gives a service a name of its own (normally `main`), so two can run on one PC for tests. `--data-dir` sets another data folder.

### The private Ubuntu on Windows

- It is a separate WSL distribution, made from the official Ubuntu 24.04 image with a checked checksum.
- Never touch other distributions or `.wslconfig`, and never call `wsl --shutdown`. Only `--terminate Corevoy` is allowed.
- All WSL2 distributions share **one** network and **one** kernel. So a space must not reach services on `localhost` of Windows or of another distribution, and our firewall rules must match only our own user ids.
- `COREVOY_TEST_DISTRO` gives another name for tests. It is compiled in only with the feature `fake`, so a released program cannot be pointed at another distribution.

## Protocols

| Between | File | Form |
|---|---|---|
| PC and PC | `crates/core/src/peer.rs` | postcard with a length in front, at most 1 MiB per frame. ALPN `corevoy/1`, pairing `corevoy-pair/1` |
| Service and helper | `crates/guest/src/proto.rs` | postcard. `VERSION` is for the messages, `SETUP_VERSION` for the content of the private Ubuntu |
| Window or `voy` and service | `crates/core/src/api.rs` | One JSON object per line |

postcard numbers the variants of an enum. **Add new variants only at the end**, and never add a field to an existing message. Otherwise PCs with different versions misunderstand each other.

## Security rules

Each rule needs a test. A change that weakens one is not merged.

1. The caller is the key that iroh checked. No field in a message can say who you are.
2. One function decides about access on a sharer: `ps_core::trust::access`. Every request of another PC passes it, also on open streams: they are checked again at least every 30 seconds and stopped when access is lost. Two requests are answered without it: the time, and `Hello`, which may bring the fresh signed list that access needs. An unknown caller gets nothing from `Hello`.
3. Group lists, passes and cancels are signed, each with a domain of its own. A permission lasts 24 hours and is renewed. A guest can never pass it on. A pass ends when its giver is removed, and its use counts in the giver's part.
4. Pairing uses SPAKE2 on the code, bound to the keys of both PCs. The 6-digit code lasts 10 minutes with 5 tries. The invite link holds 128 random bits and lasts 1 hour. Both work once. People compare three words, and the owner approves. Nothing is granted before that.
5. A space has an own Linux user and a rootless Podman container: no new privileges, no capabilities, own network, own process and user numbers, no Windows drives (`automount` and `interop` are off), no files of other spaces. Private, link-local, CGNAT and multicast addresses and the PC itself are blocked, IPv4 and IPv6. DNS goes only to the resolver. Internet can be switched off. Processor, memory, processes and disk have limits.
6. The sharer reserves power before it accepts a job. What the owner keeps for themselves is never lent. All reservations together never pass the limit, also when requests come at the same moment.
7. Everything from another PC is hostile. Sizes are limited before memory is taken, content is checked by its hash, and paths are checked by the one function `ps_files::path::check` (no absolute paths, `..`, drives, device names, `:`, dot or space at the end, names that differ only in case). Links are never followed or created on Windows.
8. `.env*` and files that look like keys are not sent, unless the user allowed `.env` for this project. Returned programs and files that start by themselves (`.git`, `.claude`, `.vscode`, `.idea`, `.husky`, CI files and similar) wait for review. They are never written silently, and we never run anything that came back.
9. No shell text is made from data, only argument lists. Secrets, output, file contents and prompts are never logged.
10. The local pipe or socket accepts only the current user of this PC. The window has a strict content policy, loads no remote pages, and has only the commands it needs.
11. The private key is protected with DPAPI on Windows. On Linux it is a file that only its user can read.
12. The audit log only grows, and each entry holds the hash of the one before. User and sharer keep their own copies.
13. Relays are off until the user turns them on. No telemetry. No request to a server of ours.
14. When sharing is off or paused, everything that uses power is refused: reserving, sending files, starting, attaching and tunnels. With "pause, but let running jobs end", running jobs may go on. What uses no power stays possible: seeing that the PC does not share, getting finished results, stopping a job, deleting copies, comparing logs, leaving the group.

## Quality rules

- `unsafe` only in small system wrappers with `#[allow(unsafe_code)]` and a reason. No `unwrap` or `expect` outside tests and proven constants.
- What is not finished returns a clear `PsError`. No silent stubs.
- Every long wait has a timeout and can be cancelled. Queues have limits. Nothing polls faster than once a second without need. Goal for the idle service: under 1 % processor and 60 MB of memory.
- Numbers that cannot be measured are `None`. The window shows "Not available".
- Visible text is simple English.
- Libraries are well known and have a permissive licence (MIT, Apache-2.0, BSD, ISC, MPL-2.0).
- Tests belong to the code. Say what was tested for real, with a fake, or not at all.

What we know to be weak is in [Known-risks.md](../../Known-risks.md).
