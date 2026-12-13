# Private pilot verification

Each entry distinguishes the installed build from checks made with disposable data. Keep backup material and production logs outside this repository.

## 0.0.9 · Routines · 13 December 2026

- Installed Core from `a8348615` with profile format 7 and Codex 0.177.3. Checked the active executable, TLS identity and authenticated service status. Set the pilot time zone to America/New_York. The two pairings and notification registrations survived the stopped upgrade.
- Installed signed build 8 on the Mac and paired iPhone. Verified the Mac process and the iPhone installation. The phone was locked at the launch attempt. Each client retained six history rows, two draft slots and one reaction, verified against encrypted pre-upgrade copies. Delivery on a locked phone and tap routing remain separate [hardware checks](NEXT.md).
- Ran `make check`, `ops/drill` and the [Apple tests](app.md). The workspace passed 137 tests plus the restart harness. The Apple suite passed 94 tests. The synthetic format 5 to 7 rehearsal retained the original drafts and permissions.
- In a disposable signed-in profile, requested a reminder, restarted and verified a single delivery after replay. Scheduled a summary, changed the source decision before the deadline and checked that both clients received the new value. A false condition stayed quiet. One earlier model attempt stalled. We verified there was no saved job before retrying. No automatic resend was added.

## 0.0.10 · Agents and Soul · 13 December 2026

- Installed Core from `7cd5ea6c` with profile format 8. Verified the release checksums, live process, service status and pinned TLS identity. Confirmed the original roster, Chad’s exact Soul, both paired devices and both notification registrations.
- Installed signed build 9 on the Mac and paired iPhone. Verified the running Mac and both installed versions. The phone was locked at the launch check. Both client caches retained the same six history rows, two draft slots and one reaction. The Mac loaded the roster. Opening the upgraded cache on the physical iPhone still requires an unlocked launch.

- In a disposable signed-in profile with two clients, ask whether an agent could compare quotes. Check that no agent was created. Explicitly create Alex and ask about two prices. The new chat selected the cheaper all-in price. Change the greeting, ask about the prior case and verify the answer uses both. Restart, undo to revision 1 and transfer the main role to Alex. Both clients retained separate histories.
- Ask Chad to change its own closing line. Read the Soul before approval. It was unchanged. Restart, send the approval phrase, then ask a simple question. The Soul advanced by one revision and the new closing line appeared on the next answer.
- Run `MEESEEKS_STRESS=1 cargo test --locked -p meeseeks --test restart`. One hundred cold terminal connections to a warm local gateway created 100 distinct jobs with zero failures. Local sync took 24.7–40.7 ms, with a median of 30.3 ms and a 95th percentile of 38.4 ms. This run did not measure mobile networks.
- Rehearse the format 7 to 8 upgrade with synthetic data, a model stand-in and two local clients. Replay queued messages, restore an encrypted snapshot and resume the specialist. Six independent draft slots, the original twenty events, the four scoped note records and all twelve completed jobs matched. A future format was rejected before activation. See the [reproduction steps](agents.md#check-recovery) and [upgrade procedure](operations.md#upgrade-or-roll-back).

## 0.0.11 · Conversational memory · 13 December 2026

- Installed Core from `eec6c2b1` with profile format 9 after checking the stopped snapshot on the host and the Mac. Verified the running executable, release checksums, sign-in, TLS identity, both pairings and notification registrations. Chad’s existing instructions survived unchanged. Automatic capture was off.
- Installed signed build 10 on the Mac and paired iPhone. The Mac loaded the current roster into cache version 5. The locked phone reported the new build. Its cache was still on version 3. Each client retained six history rows, two draft slots and one reaction. Both outboxes were empty. The physical phone still needs an unlocked launch.
- The workspace passed 211 tests plus the restart harness. The Apple suite passed 99 tests. The recovery drill passed. The separate Hindsight relay still used the earlier search size at this milestone.

- Start Core from `7cd5ea6c` with a new synthetic profile. Pair two clients, save a private note and a company note and set one recurring reminder. Stop Core. Start 0.0.11, inspect the imported notes, enable capture and correct a fact. The roster, Soul, events, both client histories and reminder survived the upgrade from format 8 to 9. The old worker refused the migrated profile. After restart the new worker returned the same receipt and kept both revisions and the permission setting.
- Run [the chat exercise](memory.md#try-it-in-chat) in a disposable signed-in profile. The two runs saved the standing business rule, skipped the hypothetical and one-off changes, showed the source after restart, shared only with Alex, changed the quoting currency and honored opt-out. An explicit save still worked. Forget cleared the saved text and excerpts.
- Share a distinctive synthetic label, ask the recipient for it, then revoke access. The recipient gave the label before revocation and answered UNKNOWN afterwards, both immediately and after restart. The provider started a new thread on revocation. An earlier build reused the old thread. The owner could still read the original messages. Archive only the test threads and verify their absence from active threads.
- Run `make check`, `ops/drill` and the Apple crate tests. The [session tests](../crates/device/tests/context.rs) cover old offline grants, cache upgrades, wrong-agent receipts, revocation, temporary replies and stale policy versions. The [memory tests](../crates/meeseeks/tests/memory_changes.rs) cover access changes and the point at which old sources stop being visible to a model.
- With a disposable Hindsight 1.3.0 service, embedded PostgreSQL and local inference, index ten earlier versions and one current correction. Ask the same indirect question ten times across two independent profiles. With a 256-token page, old versions occupied all slots and the current note appeared in zero of ten searches. With 1,024 tokens it appeared in ten of ten. The clean control stayed at ten of ten. This bounds the observed failure. It does not guarantee every future ranking. Core rejected all old IDs in both runs. Local topic lookup kept working after a simulated outage.

## 0.0.12 · Conversation continuity · Candidate checks

- Reopen a stopped profile with two conversations. Search the first for a synthetic phrase that appears in both. Only that agent’s original message and reply came back. Direct device attempts, old grants, a wrong turn, a revoked device, oversize reads and a fifth lookup failed.
- [Repeat the same question](continuity.md#cost-and-evidence) before and after two native compactions. All three answers used the original source and the correct date. The same thread and current Soul survived both restarts. Archive only the disposable test threads and verify that none remain active.
