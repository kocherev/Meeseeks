# Archived lead reviews

The pilot’s fixed lead review has ended. Existing conversations and completed reports stay available. An unfinished review is held for inspection at startup. Core never starts or resumes it.

An older device can have a list waiting offline. Update both the server and the app. The new app waits for archive support before it sends that request to the server. The request stays in chat with a notice. No agent receives the list. An exact retry of a previously accepted message returns the original receipt.

## Read a saved report

On the server, use the owner terminal. Find the job number with `meeseeks jobs` and run `meeseeks report N`. Either job number from the original review works. The JSON contains the submitted list, both statuses, raw replies and the result if available. A missing result means the review did not finish successfully. Keep private records outside Git.

The [upgrade tests](../crates/meeseeks/tests/archived.rs) load a synthetic archive. The [restore drill](operations.md) verifies the exported report byte for byte after a backup and restore.
