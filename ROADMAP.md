# Roadmap

These are ideas, not promises. There are no dates. None of them is in version 0.1.5.

## First: prove what exists

- A long job between two separate real PCs, while the laptop sleeps.
- Two real homes, a phone hotspot, a VPN, IPv6.
- The Linux app on a real PC, and the tests of the whole service (`flows`) on Linux. Their jobs use Windows commands now.
- An outside security check, and signed programs.

Reports about these are a great help, also when everything works. Please use the [discussions](https://github.com/MuhammadTahirSundhu/corevoy/discussions).

## Ideas

| Idea | What it would do | Open points |
|---|---|---|
| Save points | Save the state of a space (packages, databases) and go back to it | Behaviour after a power cut and with a full disk |
| Proof | A recording that shows what a job did, for example a browser test | Size, and what may be recorded |
| Lend a port | A job may reach one named port of your own PC, for example a local database | Must stay closed by default, one port at a time |
| Graphics cards | Let a job use the graphics card of the other PC. NVIDIA first | How safe the driver interface is, and tests on PCs with a card |
| Docker in a space | Use Docker inside a job | **Only if the isolation stays as strong as now.** If attack tests do not pass, it will not come |
| Approve from the phone | Answer a question of a job or an agent from the phone | No server of our own, and a safe way to pair the phone |

Work on some of these was started in private. If you want to work on one, open an issue first.

## Not planned

- Joining several PCs into one faster PC for one command.
- Sharing power with strangers.
- Telemetry or a required account.
