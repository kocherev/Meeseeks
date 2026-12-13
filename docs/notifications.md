# Notifications on Mac and iPhone

Push is off unless the owner configures Apple Push Notification service (APNs) and the device opts in. Each alert carries a generic Meeseeks status, a job number and an opaque code for that job and pairing. The app finds the agent from the synced job. An alert cannot choose an agent or switch accounts. Prompts, answers, previews and credentials stay out of the payload. Always synchronize the conversation on resume, even if no alert arrived.

The app checks the code against its saved pairing before selecting a result. This works before the network reconnects. Taps cannot select messages while signed out or while alerts are off. Alerts from earlier pairings cannot select a message after pairing again. Older servers omit the code, so updated apps skip automatic selection for those alerts. Update both the server and the apps for full protection.

A tap can arrive while the device is offline. A receipt for a newer outgoing message can arrive before the result named in the alert. The device waits for the ordered inbox updates. The app then opens the visible message, or clears the pending alert if the result is hidden or unavailable. A different pairing still invalidates the route.

## Signed pilot

1. Enable Push Notifications on the app's explicit Apple App ID. Use the same bundle ID on both platforms. Sign both builds with matching provisioning profiles. Check the signed [iPhone entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/aps-environment) and [Mac entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.aps-environment).
2. Use a [topic-specific APNs signing key](https://developer.apple.com/documentation/usernotifications/establishing-a-token-based-connection-to-apns) for that bundle and environment. A development profile uses the sandbox. Distribution uses production. Keep them on separate installations.
3. Store the provider key and JSON config outside the checkout. Use absolute paths, service-account ownership and mode `0600`. Configure `MEESEEKS_APNS_CONFIG` with the JSON file path. Only the server needs the key. Never put it in the app, logs or command line.

```json
{
  "environment": "sandbox",
  "topic": "com.kocherev.meeseeks",
  "team_id": "ABCDEFGHIJ",
  "key_id": "KLMNOPQRST",
  "key_file": "/var/lib/meeseeks/secrets/provider.p8"
}
```

4. Pair each [signed app](app.md#build), then opt in to alerts. The app [registers with APNs](https://developer.apple.com/documentation/usernotifications/registering-your-app-with-apns) on each enabled launch. The server associates the latest token with the authenticated device. Keep all server backups encrypted.

## Receipt and recovery

On the server, use `meeseeks status` to check the number of registered devices and the counts of retained alerts from the past 24 hours. The owner socket reports no push tokens. An `accepted` count confirms that Apple accepted a request. Check for the banner on the device separately.

The service queues alerts when a job finishes, fails or needs review. A [reminder](scheduling.md) sends a generic alert only when due. Creating, listing or editing a schedule is quiet. An agent task or script can alert you when its result is ready or the run needs review. A [quiet check](scheduling.md#quiet-checks) sends no alert. The same transaction saves the job and queues the alert. The dispatcher releases the database lock before contacting Apple. Revoking a device or resetting devices removes each affected registration and outstanding alert. An alert already sent to Apple can still arrive.

The app stores the preference locally and keeps any unconfirmed APNs token in memory only. **Ready on this device** means the server confirmed the registration. An offline opt-out survives a restart. Reopen the app with a connection to let it finish. Alerts may continue until the server confirms removal. On return, the app checks [system authorization](https://developer.apple.com/documentation/usernotifications/asking-permission-to-use-notifications) again without prompting.

One sender signs ES256 provider tokens, refreshes them after 50 minutes and uses one HTTPS endpoint selected by environment. It makes up to three attempts per alert. The server stops submitting the alert after one hour. A stable identifier for the bundle, installation, pairing, job and status lets [APNs merge repeat alerts](https://developer.apple.com/documentation/usernotifications/sending-notification-requests-to-apns).

| Result | Action |
| --- | --- |
| Accepted | Record acceptance. Check the physical device to confirm delivery. |
| Invalid token | Retire only the registration used for that attempt. Check topic and environment if multiple devices fail. |
| Retry after | Recheck access and preferences before a bounded retry. Wait at least 15 minutes after a server error. |
| Rejected | Check the provider settings before sending more alerts. |
| Uncertain | Preserve the job result and avoid automatic resend. |

The server requests immediate delivery of visible alerts with priority 10. Check the visible alert and the result it opens. Sound depends on system permissions. Apple can delay, group or discard notifications. Alert status must never change the underlying job or trigger another model turn. See [Apple's response guide](https://developer.apple.com/documentation/usernotifications/handling-notification-responses-from-apns).

## Verification

Run these checks with permission to bind a loopback socket.

```sh
cargo test --offline --locked -p meeseeks-notify
cargo test --offline --locked -p meeseeks --bin meeseeks local::service::push
cargo test --offline --locked -p meeseeks-device session::push_tests
cargo test --offline --locked -p meeseeks-device --test alerts
cargo test --offline --locked --manifest-path crates/app/Cargo.toml notifications::
```

The provider tests generate temporary keys and a local TLS certificate. They verify the signature and refresh interval, private configuration, HTTP/2 requests, repeat IDs, alert content and response handling. The server tests cover job rollback, retry limits, restart, token replacement, opt-out and offline reset. Device tests check offline opt-out and mismatched registration replies. Mac tests use synthetic callbacks to check registration and tap routing. These tests never contact Apple.

For each physical device, record the build, environment, network, alert type and observed delay. Use a synthetic job. Check the following before relying on push.

- Lock the phone or put the Mac app in the background. Complete the job elsewhere and check the alert. Tap it and verify the selected result.
- Repeat while offline, reconnect and check that the conversation catches up. Reopen the app from a cold start.
- On a test installation, leave one alert in Notification Center. Sign out, pair again with the same test server, turn alerts on and open settings. Tap the old alert. Settings must stay open even though the same job is in the new history. A fresh alert must select its own result.
- Deny notification permission, opt out, sign out and revoke a paired device in separate trials. Check that the server stops sending to that registration.
- Disable alerts in system settings while Meeseeks runs in the background. Reopen Meeseeks and check that the switch turns off.
- Verify that a second device still receives alerts after the first opts out. Check that replaying a completed job does not trigger another alert.
