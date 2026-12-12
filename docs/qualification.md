# Review a lead list

Start [Core](local.md#attached-terminal) and send `/qualify demo` to Chad. The demo uses four fictional records. Expect one Florida match, one rejection, one duplicate and one lead that needs evidence. Check the actual decisions before using the result. The model can make mistakes.

```text
You → Chad → Sales checks the evidence → Chad reviews every row → You
           └────────────── Core saves the list and both replies ───┘
```

This is a read-only pilot. Use synthetic information. The original message and both summaries sync to all paired devices. Codex receives the records for review. Core does not look up companies, add them to a CRM or contact them.

## Inspect the result

Run these commands on the server. Use the job number from the first command in place of `1`.

```sh
target/debug/meeseeks submit --id monday '/qualify demo'
target/debug/meeseeks wait 1
target/debug/meeseeks report 1
```

Only the local owner can request the JSON report. Either job number works. It includes the input batch, both statuses, the raw replies as strings and the validated result. Treat model text as untrusted data. A missing result means the review has not passed. Keep exports outside Git.

## Use a different list

In Chad’s chat, type `/qualify` and paste a JSON object after a space. In the Apple app you can also type `/qualify`, select **+** and choose a UTF-8 `.json` file. Inspect the text before you send it. Use one line in the attached terminal.

```json
{
  "criterion": "The business is in Florida.",
  "leads": [
    {"id": "a", "key": "bay", "name": "Bay Dental", "evidence": "Located in Tampa, Florida."},
    {"id": "b", "key": "oak", "name": "Oak Dental", "evidence": ""}
  ]
}
```

- Use 1–25 records and up to 32 KiB of JSON. Use the exact fields above. The encoded request must fit in 64 KiB. Do not attach an image.
- Give one criterion of up to 500 bytes. Give each record a unique ID of up to 64 ASCII letters, digits, periods, underscores or hyphens. Use up to 160 bytes each for the key and name and 1,000 bytes for evidence.
- Use one stable key per business. Core trims spaces and ignores ASCII case. The first listing wins. Later listings link to the original. A missing source needs review. At least one original must have evidence.

## How the review works

Sales receives only distinct records with evidence. Each decision needs a short reason and an exact quote from the same record. Core checks the IDs, limits and quotes. Chad receives the original list and proposed decisions. He can agree or ask for review with a reason. He cannot promote a lead. An exact quote alone does not prove the conclusion.

Each step uses a temporary Codex conversation with tools disabled. It cannot resume the agent’s regular chat. The ledger keeps the records, including rejections, across service restarts. The final message gives totals and up to three matches. Long or link-like text stays in the report.

## If the review stops

- If an older server cannot review lists, the new app keeps the message on the device. Upgrade the [server](operations.md#upgrade-or-roll-back) first.
- If the list is invalid, correct the original text. No model turn ran. A changed submission needs a new ID.
- If a receipt is lost, repeat the exact same command with the same ID. Core reuses the two jobs. A new message creates a new request.
- If Sales has finished and the service stops before Chad starts, only Chad’s review remains queued. An interrupted turn or invalid quote needs inspection. Core never silently reruns it. Stop in Chad’s chat applies to pending work in both steps.

Run `make check` to test the flow offline. The [restore drill](operations.md) also compares the saved report byte for byte and checks that replay starts no new work.
