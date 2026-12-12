# Next assignment · Prove the network path

**Baseline** · Core v0.0.3 has a private local HTTP gateway, independent device queues and cursors, and an owner-only control socket. Read the [local guide](local.md) and run `make check`. The [offline test](../crates/meeseeks/tests/support/service.rs) uses a Rust stand-in for Codex. Test the isolated ChatGPT login and restart separately with a synthetic conversation.

**Next** · Exercise the same request and replay rules over authenticated, encrypted transport on loopback. Keep owner commands off the device API. Use an expiring, single-use pairing invitation and verify the server identity before transmitting credentials. Test expiration, replay of the invitation, revocation during a pending read and sign-out that clears the device cache. Do not expose the local Unix sockets through a public proxy.

Before a deployment, confirm the server and domain with the owner. Use the [device test plan](connectivity.md) on the real Mac and iPhone clients. Measure network recovery separately from inference. Preserve the local control path for recovery.
