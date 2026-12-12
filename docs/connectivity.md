# Connectivity contract

**Target** · The owner can use the same conversation on iPhone and Mac without opening a terminal, manually connecting a VPN or waiting for a model before seeing history.

**Core v0.0.3 today** · One local account owns one private profile and one conversation. The [local test](local.md#try-two-local-clients) uses different credentials and local databases on the same computer. No TCP port is open. These tests do not establish physical device isolation or network latency.

| Path | Authority |
| --- | --- |
| `core.sock` | The owner controls the service, pairs clients and revokes access. Both ends check the local account. |
| `device.sock` | Axum serves HTTP requests on a private Unix socket. A paired client can submit, list or read jobs and replay events. |
| Device directory | The client stores its own secret, queued requests, event history and results. It uses the last saved sequence as its cursor. |

The service stores a SHA-256 fingerprint per credential. It checks access while holding the same lock used for revocation and job acceptance. Revocation wakes pending reads so they check again before fetching new data. The local user can still access the owner socket. Remote deployments require a separate trust boundary, encrypted transport, secure pairing and sign-out.

## What a user can trust

| Visible status | Required evidence |
| --- | --- |
| Queued on this device | The client persisted the message and its request ID before sending. |
| Received | The server committed the request, its job ID and an acceptance event together. A retry returns the original receipt. |
| Running | The server has evidence the worker started the job. Closing a client leaves the job running. |
| Needs attention | A decision is required, or an external action may have completed and the outcome is unknown. Reconcile before retry. |
| Complete | The result and evidence are durable and retrievable by job ID. |

## Delivery rules

Keep request, job, conversation and runtime thread IDs distinct. A retry reuses its request ID to recover the same job. The job record must survive replacement of the runtime thread.

1. Authenticate the device and authorize the conversation on every send and resume. Never trust a supplied owner ID. Logout clears private local state. A revoked device must fail its next online request.
2. Generate a unique request ID for each deliberate send. Use the authenticated owner and request ID as the uniqueness key. Compare the immutable request, including conversation, bot and payload, on retries. Reject a changed request under the same key. Identical text sent under a fresh ID is a new request.
3. Assign each immutable server event a positive, contiguous sequence number within its conversation. Reconnect by sending the last locally committed sequence. A fresh device starts at zero.
4. Ignore duplicates, apply only the next sequence and request replay on a gap. Commit the event's effect and cursor together. Resume from the last durable cursor after a crash. If history has expired, recover a verified snapshot and its matching cursor before resuming.
5. After a worker interruption, check the last verified checkpoint. A receipt guarantees accepted work can be recovered. It cannot guarantee a third-party write happened only once.

The [replay library](../crates/replay/src/lib.rs) implements the ordering decision in rule 4. Local conversation recovery and remote job delivery need separate tests.

## Demonstration across devices

- Send a synthetic two-minute job from iPhone. Drop the reply after the server commits. Retry, lock the phone and switch from Wi-Fi to cellular. On Mac, observe one job in the same thread.
- Sleep the Mac and force-quit the phone client. Verify the server finishes the job with both absent. Reopen both and compare their final event sequences and result with the server.
- Repeat with an offline send, duplicate and delayed events, a gateway restart and an expired session. Restore a backup into a clean instance. Verify accepted work and recovered results.
- Revoke a device. Verify that new events and cached server responses cannot be fetched. Check sign-out clears the local cache and queued private content.

## Release targets

| Measure | Proposed target |
| --- | --- |
| Open to cached history and usable composer | p95 ≤ 1 second, including authorized offline use |
| Send to durable receipt on a healthy connection | p95 ≤ 2 seconds |
| Network restored to current conversation visible | p95 ≤ 3 seconds |
| Acknowledged work lost, duplicate jobs, missing results, unauthorized reads or writes | Zero in the suite |

Use at least 100 trials per applicable device and network path. Report version, device, path, sample count, failures and percentiles. Separate cold starts from warm resumes. Report failed trials even if no latency could be measured. Once a model is connected, measure first output separately.
