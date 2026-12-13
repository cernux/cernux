# Code signing policy

**Status:** Cernux has applied to the SignPath Foundation's free code signing programme for
open-source projects. Until the first signed release, the Windows installers are not code-signed
(see [Limitations](LIMITATIONS.md)). This page describes how signing works from then on.

## What is signed

On Windows: the program (`cernux.exe`), the installer (`Cernux_<version>_x64-setup.exe`), the MSI
package (`Cernux_<version>_x64_en-US.msi`) and the helper libraries the installer runs. Windows
shows **SignPath Foundation** as the publisher.

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by
[SignPath Foundation](https://signpath.org/).

The macOS and Linux packages are not code-signed (macOS would need a paid Apple Developer ID).
Every file of every release, on every system, can be checked with `SHA256SUMS.txt` and the build
provenance attestation: see [Verifying a release](../SECURITY.md#verifying-a-release).

## How a release is built and signed

1. A release is built only from a version tag of
   [github.com/cernux/cernux](https://github.com/cernux/cernux), by the release workflow
   ([`.github/workflows/release.yml`](../.github/workflows/release.yml)) on GitHub-hosted runners.
   Nothing that is published is built or signed on a personal computer.
2. The files to sign are stored as artifacts of that workflow run and sent to SignPath, which
   checks that they were built by this repository's workflow.
3. A person in the approver role approves each signing request by hand. Nothing is signed
   automatically.
4. The signed files are published on the [Releases page](https://github.com/cernux/cernux/releases)
   with `SHA256SUMS.txt`, an SBOM and a signed build provenance attestation.

Every signed file carries the product name "Cernux" and the version of the release.

The update packages Cernux installs by itself (listed in `latest.json`) are also signed with the
project's own update key, and Cernux checks that signature before installing them.

## Team roles

* **Committers and reviewers:** members of the [cernux](https://github.com/cernux) GitHub
  organisation with write access to the repository. Code contributions from outside the project
  are not accepted for now ([CONTRIBUTING.md](../CONTRIBUTING.md)).
* **Approvers:** the [owners of the cernux GitHub organisation](https://github.com/orgs/cernux/people).

Everyone in these roles uses multi-factor authentication for GitHub (required by the organisation)
and for SignPath.

## Privacy

Cernux connects only to what you set up: your SSH servers, your password managers (KeePassXC on
your computer; Bitwarden, Vaultwarden, 1Password and Passbolt through their own programs or the
server you enter) and your host sources (Zabbix, Proxmox VE).

The one connection it makes by itself is the update check: one request to github.com shortly
after you unlock Cernux and then once a day. It sends the address of the update file and the
updater's User-Agent, nothing that identifies you or your computer; GitHub sees your IP address
and the time. You can switch it off in Settings › General.

Cernux has no account, no telemetry and no crash reports. AI assistants you register run as their
own programs: Cernux sends nothing to any AI provider.

## Reporting a problem

If a signed file does not match this policy, or you think it is harmful, report it privately in
the repository's [Security tab](https://github.com/cernux/cernux/security) (**Report a
vulnerability**). You can also contact the [SignPath Foundation](https://signpath.org/).
