# Known risks

Full protection between the two sides is not possible while one PC works for another. This page lists the risks we know, what protects today, and what could be better. If you find a new one, please report it as described in [SECURITY.md](SECURITY.md).

"By nature" means that no app of this kind can remove it completely.

## For the person who uses the power
| # | Risk | What protects today | Could be done later |
|---|---|---|---|
| 1 | The owner of the other PC controls that PC, so they could read the copied project, the output and the Claude or Codex sign-in there (by nature) | Only trusted people in a group. `.env` and key files are not sent. The app says it clearly and asks once for each PC before the first project or sign-in goes there | Sign out of the tools after each job |
| 2 | A harmful PC could send back false results or changed code, which runs when the user starts the project | Files that start by themselves wait for a check. Old versions are kept | Show all changes before they are taken |
| 3 | A tool that starts files by itself, but is not on our list of names | The list covers the common tools | Extend the list |
| 4 | A job that empties many files, instead of deleting them, is not stopped | Old versions can be restored | Ask, as with many deleted files |
| 5 | Some Claude rules are not visible to our hook: rules given at the start, for one session, or by a company program | Rules in the settings files are followed | Ask the makers of Claude Code for a way to read them |
| 15 | The numbers about a job (time, processor, result) come from the other PC. A dishonest PC could send false ones | Only trusted people in a group | Compare with a second PC |
| 16 | A web page opened from a program on the other PC runs in the user's own browser. The owner of that PC could change it, and pages on `localhost` share their cookies with other ports | Only ports that were asked for, only from this PC, only while the job runs | An own name for each page, so cookies are apart |

## For the person who shares the power
| # | Risk | What protects today | Could be done later |
|---|---|---|---|
| 6 | Programs of others run on this PC. A flaw in Linux, WSL or Podman could let one out of its space (by nature) | Own Ubuntu, own user and container per person, limits. Two checks of our own were done (51 of 52 attacks on the walls failed as they should). **No outside expert has checked it yet** | A full virtual machine per person |
| 7 | The user's programs use this PC's internet connection and address | Internet can be switched off | Limit to chosen websites |
| 11 | If something with full rights in the private Ubuntu deletes our firewall table, a space can reach open ports of this PC through one address (10.255.255.254) for a few seconds | Only root in that Ubuntu can delete it, and it comes back by itself within about 5 seconds while the app runs | A second layer that filters by port |

## Connection
| # | Risk | What protects today | Could be done later |
|---|---|---|---|
| 8 | During an attack a known PC that calls from a new address can be blocked for a while | Places are kept for known addresses | More places, or a relay of our own |
| 9 | Someone in the same network can crowd out the right PC while a code is typed | The invite link is not affected | Show a list of the PCs found |
| 12 | On Linux the key of this PC is a plain file that only its user can read. On Windows the system encrypts it too. A program of the same user, or somebody with the disk of a PC without disk encryption, could copy it | File and folder are closed for other users. A PC can be removed from the group | Use the password store of the Linux desktop |
| 13 | Over the internet, the two PCs find each other through public servers of others. If no direct way exists, the data goes through them. Their operator sees the internet addresses, the times and the amounts, not the content (it is encrypted between the two PCs). They are meant for testing, without a promise that they work | Off until the user turns it on. Direct is tried first | A server of our own (costs money) |
| 14 | A copy that was interrupted leaves its finished pieces on the other PC for up to 2 days, so it can go on | The same person who gets the project has them, nobody else | Shorter time |
| 17 | The free public relay is slow (about 0.4 Mbit/s measured) and can break off for some seconds. Lines that lose many packets are slow too | The direct way is tried first; the relay only helps when it fails. The time is shown before a big copy, and a cut copy goes on | A relay of our own (costs money) |
| 18 | The private Ubuntu can be on another disk. If Corevoy is removed while that disk is not connected, the files with the spaces of others stay on it | Corevoy says that the disk is missing. The folder is called `Corevoy` and can be deleted by hand | Ask to connect the disk before removing |
| 19 | Direct use has no private space and no limits: whoever controls the chosen PC can read, change and delete everything of the user on this PC. Every PC in the personal group counts as an own PC | Off at first, turned on at this PC, for one PC, always shown, ends at once. Runs as the normal user, not as administrator | Ask again after some days |
| 20 | The permission for AI agents relies on what the other PC says. A program there can pretend to be the person | Agents that use Corevoy's own tools are marked and refused. The other PC is one of your own | Confirm each agent command at the PC in use |
| 21 | Commands of direct use are in the history of both PCs. A password typed as part of a command is in there too | The window and the notes say what is written down. What is typed inside a terminal is not | Hide known patterns |

## Program and code
| # | Risk | What protects today | Could be done later |
|---|---|---|---|
| 10 | The code is public. Attackers can read it too, and anyone may publish a changed copy under a similar name (by nature). The programs are not signed, so Windows cannot show who made them | Everyone can check the code and report problems. Get the app only from the [releases page](https://github.com/MuhammadTahirSundhu/corevoy/releases) of this project | Signed programs, an outside security check, builds that others can repeat |
