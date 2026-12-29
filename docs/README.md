# Nearnet documentation

[Follow a request from the screen to the code](follow-a-request.md).

For a first run, follow the [setup instructions](../README.md#setup-and-command-reference). Run `make demo` to open Firefox or `make dashboard` to explore orbital routes.

## Browsing offline

- [Browser walkthrough](demo.md) - disconnect a relay, read a local copy and see what happens when the publisher revokes it.
- [Glossary](glossary.md) - delivery modes, network terms and metrics.

## How Nearnet works

- [Interactive architecture explorer](architecture-explorer.md): follow a request, inspect components, and find the code behind each step.
- [Architecture](architecture.md) - processes, trust boundaries and local deployment.
- [Protocol specification](spec.md) - wire formats, limits, validation order and errors.
- [Federation](federation.md) - peer authentication, routes and queues.
- [Archive delivery](carriage.md) - how each relay checks a signed bundle.
- [Publisher and cache policy](authority.md) - who can store, serve or forward a copy and when it expires.
- [Vault storage](storage.md) - SQLite migrations, durability and capacity limits.

## Experiments

- [Design and evaluation](design-and-evaluation.md) - what counts as a completed request and how we account for resources.
- [Orbits and routing](orbit.md) - contact windows, route selection and the dashboard.
- [Shared links](trunk.md) - what happens when regions compete for bandwidth.
- [Peer replay](replay.md) - where the simulator and live processes should agree.
- [Analysis](analysis.md) - metric definitions and how to rebuild the tables and figures.
- [Verification](verification.md) - run checks, inspect results or resume a run.
- [Past runs](provenance.md) - recorded experiment history and the tests for each feature.

## Project files

[Contributing](../CONTRIBUTING.md) | [Security](../SECURITY.md) | [Citation](../CITATION.cff) | [Paper source](../paper/main.tex) | [Demand data](../data/README.md) | [Third-party software](../THIRD_PARTY.md) | [Notice](../NOTICE) | [License](../LICENSE)
