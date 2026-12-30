# Security Policy

Run Nearnet on an isolated test host. Its local control ports accept commands without authentication. See [protocol section 8](docs/spec.md), [archive delivery](docs/carriage.md) and [peer federation](docs/federation.md) for the security assumptions.

## Testbed scope

- Automated harnesses bind only to `127.0.0.1`, use reserved `.test` hostnames, and create disposable certificates, browser profiles, and test keys in temporary directories. They do not modify system trust stores or user browser profiles.
- The `peer` and `carriage` control interfaces are unauthenticated loopback TCP sockets. Host and OS user isolation is the trust boundary; do not expose them on non-loopback addresses.
- The gateway, archive, and federation processes implement a research protocol profile. Wire interoperability with flight DTN stacks, production key management, and hostile-network hardening are out of scope.
- Use the lab only against systems and accounts you own or are authorized to test. Do not point harnesses at third-party origins or real credentials.

## Plotting dependency

Matplotlib installs Pillow 13.0.0 in the lab environment. [GHSA-rr9w-vmjp-9cg9](https://osv.dev/vulnerability/GHSA-rr9w-vmjp-9cg9) describes a crash in Pillow's ImageMath operations. Nearnet plots numerical results and does not accept uploaded images for analysis. The [evidence tests](lab/test_evidence.py) rebuild the figures with ImageMath and its native extension unavailable and compare them with the recorded files.

Keep the lab environment separate from tools that process untrusted images. When a fixed release is available, update the pin and dependency inventory, then regenerate the affected manifests and verify the figures.

## Reporting a vulnerability

Do not open a public issue with exploit details. If GitHub private vulnerability reporting is enabled for `jacobzymet/nearnet-project`, use the repository Security tab; otherwise contact Jacob Zymet through GitHub. Include the reproduction steps, expected and actual behavior, and impact. Remove real credentials, private keys, and personal data from reports and fixtures.
