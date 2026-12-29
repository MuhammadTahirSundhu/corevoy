# Security

Corevoy runs commands of one person on the PC of another. Reports about security problems are very welcome.

## Report a problem

Please do **not** open a public issue. Use the [private report form on GitHub](https://github.com/MuhammadTahirSundhu/corevoy/security/advisories/new).

Helpful in a report:

- the version and the system of both PCs
- the steps, or a small example
- what an attacker gains, and what they need before (for example: same network, member of the group)

One person maintains this project, so there is no promised answer time. You will get an answer as soon as possible, a fix is worked on in private, and the problem is published together with the fix. You will be named in the notes if you want that. There is no reward program.

Please test only with your own PCs, not with the PCs or data of others, and do not attack the public relays. They belong to another organization.

## Supported versions

| Version | Security fixes |
|---|---|
| Newest release | Yes |
| Older releases | No, please update |

The app does not update itself. To hear about fixes, choose "Watch", "Custom", "Releases" on the GitHub page.

## What counts

Examples of real problems:

- A job leaves its space: it reads files of the sharing PC or of another person, reaches the home network, or gets more rights.
- A PC gets access without approval, after it was removed, or while sharing is off.
- Someone in the network reads or changes the traffic, or guesses a pairing code.
- A file that comes back is written outside the project, or a file that starts by itself is written without asking.
- `.env` files or keys are sent, or secrets appear in a log, although this was not allowed.
- Another user of the same PC controls the service.

## Known limits

These are known and listed with their reasons in [Known-risks.md](Known-risks.md). A new way to make one of them worse is still worth a report.

- The owner of a PC that gives power can read what runs there, and can change it.
- Jobs of others share the Linux kernel of the private Ubuntu. A flaw in Linux, WSL or Podman could let one out.
- A program that already runs as your own user can do what you can do.
- The programs are not code-signed.
- No outside expert has checked the project.

The security rules of the code are in [ARCHITECTURE.md](app/docs/ARCHITECTURE.md#security-rules).
