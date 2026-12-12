<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
# The update key (public half only)

`update-signing.asc` is the public half of the key that signs `SHA256SUMS`
of every release's update files (ADR 0026). `just build-image` puts it into
the image as `/usr/lib/systemd/import-pubring.gpg`; `systemd-sysupdate`
refuses update files whose signature it cannot check with it.

While this file is missing, the image has an empty keyring and accepts no
update at all.

The private half never enters this repository, a log or a chat. It lives in
the secret `UPDATE_SIGNING_KEY` of the GitHub environment `release`
(owner's decision, 2026-11-15), not in a plain repository secret: the
environment allows only the main branch and asks the owner to approve each
run, so a workflow file on another branch cannot read the key. Only one job
(`release-publish`) holds it: the build job (`release-image`) has no secret
and read-only access, hands its files over as an artifact, and the publish
job checks them against their hashes and signs. It moves offline before the
public release.

The current key is the **alpha key** (owner, 2026-11-23), made for 0.2.7:
ed25519, fingerprint `3016 870C 1586 8376 1DFD  B9F7 04AD F4FC 6CF1 9307`.
It is replaced by a better-guarded key before the beta (ADR 0026 item 4).
