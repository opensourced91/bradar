# Security policy

B-Radar handles a user's wallet descriptors, their transaction history and the access to their
own node, so a vulnerability can expose someone's finances. Please report it privately.

## Reporting a vulnerability

Use GitHub's private vulnerability reporting: on the repository's **Security** tab, choose
**Report a vulnerability**. The report stays private between you and the maintainer until a fix is
released. Please don't open a public issue or pull request for a vulnerability.

Include what you can:

- the version or commit, and the operating system;
- what an attacker can do, and from where (a web page, another local process, the node, the
  network, someone holding the data files);
- the steps to reproduce it, ideally against the test fakes (`cargo run --example fake_electrum`,
  `cargo run --example fake_lnd`) with a scratch `--data-dir`.

**Never attach real wallet data**: no xpubs, descriptors, addresses, transaction ids, amounts,
macaroons, onion hosts, `vault.age` or `history.db` from a real data directory. Public test
vectors and the fakes are enough to show a problem.

## What is in scope

The threat model is [`docs/architecture/security.md` § Security model](docs/architecture/security.md#security-model):
a single user on their own machine, with the network, other machines on the LAN, malicious web
pages in the same browser, other local web servers, local processes without a session, a hostile
or broken Electrum peer, and anyone who obtains the data files as adversaries. Out of scope by
design: another account on the same computer, and a node that lies about the chain on purpose.
B-Radar bounds what any node can make it do (memory, time, work), but trusts its user's own node
for the facts (D59).

## Supported versions

The latest release. A fix lands on `master` and in the next release.
