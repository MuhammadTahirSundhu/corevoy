# Network test: two PCs behind two routers

It tests how two PCs find each other when each is behind a router of its own, and what happens when the line is slow, loses packets or is cut.

**Run it only in a throw-away Linux virtual machine.** It needs `sudo` and makes network namespaces and firewall rules.

1. Copy `app/` to `~/nat/src` on a Linux PC. Build the Linux helper there (`ps-guest`, see [CONTRIBUTING.md](../../../CONTRIBUTING.md)) and check the path `PS_GUEST_BIN` in `build.sh`. Then run `build.sh`. It builds the service with test spaces and lets it trust the certificate of the test relay. **Never give this build to users.**
2. Copy these files, `corevoy-service`, `voy` and `iroh-relay` (1.7.0, feature `server`) to `~/nat` in the virtual machine.
3. `python3 case.py list` shows the names of the cases. `python3 case.py direct blocked udp slow loss5 cutend` runs some of them.
4. `python3 case.py public` uses the real public relay. It sends only random test data. The relay belongs to another organization, so please do not run it often.

## Results of the last full run (version 0.1.4)

| Case | Result |
|---|---|
| Two normal routers | Direct connection, also when both homes use the same addresses |
| Direct connection or UDP blocked from the start | Goes through the relay after about 5 seconds |
| Direct connection blocked in the middle | Changes to the relay after about 20 seconds |
| Line cut for 12 to 200 seconds | The copy and the job go on, the output is complete |
| Real public relay | Works, about 0.4 Mbit/s |

Not tested: two real homes, a phone hotspot, a PC that really sleeps, IPv6, VPN.
