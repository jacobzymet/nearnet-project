# Roadmap

## Decentralized network expansion

The long-term goal is to allow independently operated networks on planets, moons and space stations to join and expand Nearnet without a central registry, governing authority or privileged planet.

The current peer federation already supports independent operators, direct certificate pinning and multi-hop forwarding without a central certificate authority. Peer relationships are configured manually, and the federation protocol currently limits paths to 16 hops.

- [ ] Decentralized peer and service discovery without a global registry.
- [ ] Distributed, contact-aware routing across independently operated networks, with bounded routing state and no fixed end-to-end hop ceiling.
- [ ] Federated identity, credential rotation and revocation without a mandatory global trust root.
- [ ] Local trust policies and authenticated route advertisements, preserving publisher signatures and authorization rules.
- [ ] Validate incremental network growth, prolonged partitions, malicious peers and recovery without a central coordinator.

These are research and implementation goals, not existing capabilities or scheduled release commitments. Expansion must remain subject to physical communication limits and local resource constraints.

See [peer federation](docs/federation.md) and [architecture](docs/architecture.md) for the current design.
