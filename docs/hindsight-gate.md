# Private Hindsight access

Run `meeseeks memory gate FILE` on the Hindsight host as a forced SSH command.
Use a dedicated key with `restrict` and a fixed command with absolute paths.
Disable forwarding and PTYs. The key grants read and write access to every
listed bank. Give it only to the trusted Core relay. Keep that relay private
because the HTTP request itself carries no proof of identity.

1. Have the relay listen on a Unix socket owned by the Core account
   (for example, `meeseeks`), mode `0600`, in a directory other users cannot write.
   The relay needs no TCP port. Stop Core and set `MEESEEKS_HINDSIGHT_CONFIG`
   to a file outside its profile with mode `0600` containing
   `{"url":"unix:///run/meeseeks-memory.sock"}`. Use an absolute path with
   ASCII letters, digits, dots, underscores or hyphens in each name.
   Avoid `.` and `..` segments. Changing the path requires fresh indexing.
   Run `meeseeks memory banks` for that profile. It reserves one bank ID per
   active agent and one for company notes at this destination. It prints a
   JSON array. This step does not create remote banks or send any notes.
2. As the Hindsight administrator, provision the approved banks. Copy their
   exact IDs to the `banks` array in a separate file on the Hindsight host.
   The other two fields are
   `url` (such as `http://127.0.0.1:8888`) and `token` (the upstream bearer token).
   Keep this file under a private directory, owned by the gate account with
   mode `0600`. Use up to 8 KiB for the file and 1–65 distinct bank IDs.
   You can list a subset. The gate checks the complete ID, including the
   generated UUID. Never copy the token to Core or put it in the SSH command.
3. Open one SSH session per HTTP/1.1 request. The gate accepts only the Core
   index and recall POSTs for those banks. It returns a confirmed receipt or
   ranked document IDs. The body and optional document header together must
   fit in 4 KiB. Each upstream response is limited to 64 KiB. Core checks
   the IDs against current approved notes.

When the roster changes, repeat the reservation with Core stopped. Give the
administrator the updated list. Provision each new bank and remove access to
archived agents' banks in the gate file. Use a gate that supports specialist
IDs before adding them. A rename keeps the existing bank ID. Index a note
only after the owner approves that revision. Removing a bank from the list
blocks future requests through this gate and leaves its data in Hindsight.

The gate has no listener, profile or bank administration commands. If a write
loses its receipt, check Hindsight before retrying that revision.

## Search compatibility

Core and the gate can be upgraded in either order. The index body stays the
same. The updated gate adds the approved document UUID as the only tag on
the upstream write. It includes that UUID as `tagged_document` in the
receipt. An older Core ignores the field. An older gate omits it. A receipt
without a matching UUID leaves that document eligible for unfiltered search.
Existing approvals cause no new writes.

Keep the original recall body with `max_tokens` set to 256. Forward the
optional `X-Meeseeks-Documents` header unchanged and keep it out of logs.
Core sends this header only when all eligible documents in the requested
bank have confirmed tags and there are at most 64. The gate accepts one
header containing distinct, lowercase, hyphenated UUIDs separated by commas
without spaces. It rejects malformed lists, duplicates and headers on writes.
The gate uses these IDs for Hindsight’s `any_strict` tag filter. It passes
no caller headers to Hindsight.

The upstream ranking budget is 1,024 tokens with a one-second search
deadline. If a relay drops the header or an older gate ignores it, the
search still runs. Old versions may then fill the page. Core rechecks local
eligibility before displaying any note. See [memory search](memory.md#optional-hindsight-search)
for the fallback behavior.
