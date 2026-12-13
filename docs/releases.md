# Private pilot verification

Each entry distinguishes the installed build from checks made with disposable data. Keep backup material and production logs outside this repository.

## 0.0.9 · Routines · 13 December 2026

- Installed Core from `a8348615` with profile format 7 and Codex 0.177.3. Checked the active executable, TLS identity and authenticated service status. Set the pilot time zone to America/New_York. The two pairings and notification registrations survived the stopped upgrade.
- Installed signed build 8 on the Mac and paired iPhone. Verified the Mac process and the iPhone installation. The phone was locked at the launch attempt. Each client retained six history rows, two draft slots and one reaction, verified against encrypted pre-upgrade copies. Delivery on a locked phone and tap routing remain separate [hardware checks](NEXT.md).
- Ran `make check`, `ops/drill` and the [Apple tests](app.md). The workspace passed 137 tests plus the restart harness. The Apple suite passed 94 tests. The synthetic format 5 to 7 rehearsal retained the original drafts and permissions.
- In a disposable signed-in profile, requested a reminder, restarted and verified a single delivery after replay. Scheduled a summary, changed the source decision before the deadline and checked that both clients received the new value. A false condition stayed quiet. One earlier model attempt stalled. We verified there was no saved job before retrying. No automatic resend was added.

## 0.0.10 · Agents and Soul · Candidate checks

- In a disposable signed-in profile with two clients, ask whether an agent could compare quotes. Check that no agent was created. Explicitly create Alex and ask about two prices. The new chat selected the cheaper all-in price. Change the greeting, ask about the prior case and verify the answer uses both. Restart, undo to revision 1 and transfer the main role to Alex. Both clients retained separate histories.
- Ask Chad to change its own closing line. Read the Soul before approval. It was unchanged. Restart, send the approval phrase, then ask a simple question. The Soul advanced by one revision and the new closing line appeared on the next answer.
- Run `MEESEEKS_STRESS=1 cargo test --locked -p meeseeks --test restart`. One hundred cold terminal connections to a warm local gateway created 100 distinct jobs with zero failures. Local sync took 24.7–40.7 ms, with a median of 30.3 ms and a 95th percentile of 38.4 ms. This run did not measure mobile networks.
- Rehearse the format 7 to 8 upgrade with synthetic data, a model stand-in and two local clients. Replay queued messages, restore an encrypted snapshot and resume the specialist. Six independent draft slots, the original twenty events, the four scoped note records and all twelve completed jobs matched. A future format was rejected before activation. See the [reproduction steps](agents.md#check-recovery) and [upgrade procedure](operations.md#upgrade-or-roll-back).
