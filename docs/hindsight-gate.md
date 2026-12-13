# Private Hindsight access

Run `meeseeks memory gate FILE` on the Hindsight host as a forced SSH command.
Use a dedicated key with `restrict` and a fixed command with absolute paths.
Disable forwarding and PTYs. The key grants read and write access to every
listed bank. Give it only to the trusted Core relay. Keep that relay private
because the HTTP request itself carries no proof of identity.

1. Stop Core and set `MEESEEKS_HINDSIGHT_CONFIG` to its private relay configuration.
   Run `meeseeks memory banks` for that profile. It prints a JSON array with
   the Chad, Sales and company bank IDs for this destination.
2. As the Hindsight administrator, provision those banks. Put the exact array
   in `banks` in a separate file on the Hindsight host. The other two fields are
   `url` (such as `http://127.0.0.1:8888`) and `token` (the upstream bearer token).
   Keep this file under a private directory, owned by the gate account with
   mode `0600`. Never copy the token to Core or put it in the SSH command.
3. Open one SSH session per HTTP/1.1 request. The gate accepts only the Core
   index and recall POSTs for those banks. It returns a confirmed receipt or
   ranked document IDs. Core checks the IDs against current approved notes.

The gate has no listener, profile or bank administration commands. If a write
loses its receipt, check Hindsight before retrying that revision.
