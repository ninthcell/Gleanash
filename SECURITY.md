# Security

Gleanash is end-to-end encrypted: the relay and anyone on the network should learn nothing about a scrapbook's contents, and a device that is not a member should not be able to read or change it. If you find a way around that, or any other security problem, please tell us privately first.

## How to report

Use GitHub's private vulnerability reporting: the **Security** tab of this repository → **Report a vulnerability**. Please include:

- what an attacker can do, and from where (the relay, the network, a removed device, a malicious link or file, another program on the same computer);
- the version or commit, and the steps or code to reproduce it;
- whether you plan to publish, and when.

Please do not open a public issue or pull request for a vulnerability before it is fixed. We will answer, tell you what we plan to do, and credit you in the fix unless you prefer not to be named.

## Scope

In scope: the desktop app, the web app (Gleanash Go), the relay, the formats and protocols (`docs/PROTOCOL.md`, `docs/FILE_FORMAT.md`, `docs/PQC_DESIGN.md`) and the signed desktop updates (`docs/DESKTOP_UPDATE.md`).

What the design does not try to protect against is written down: what the relay and the network can and cannot do is `docs/PROTOCOL.md` §10 (the relay sees a room id, connection times, IP addresses and frame sizes), and `docs/PROVEN_PROPERTIES.md` (Korean) lists what the proofs promise. A report that one of those promises does not hold is very welcome.
