# Character portraits

Settings has 25 characters and eight colors. Chad starts with blue Meeseeks and an orange tuft. The scalloped Chad is the next tile. Sales starts with teal Sprout. Each agent keeps its own character and color. The whole device uses one finish. Fluffy is the default. Choosing Flat, Fluffy or Glass from any chat changes every portrait, including new agents.

The original `character` file stores the shared finish with Chad’s character and color. On older installations with different finishes, this file takes priority. If only Sales has a saved look, its finish applies to everyone. The files still use names so gallery order can change.

[Studio](../../studio) draws the eyes, brows and mouth on every portrait. The sculpted Meeseeks and the original gallery face right. The gallery uses two body angles per finish and color. [character.rs](../src/character.rs) places each expression in its body’s 100-unit view box. The image cache shares bodies across expressions. All visible animated portraits share one blink timer. Picker tiles, sleeping portraits and Reduce Motion use still poses.

## Conversation states

A draft or attachment makes the selected agent listen. Work takes priority. The service sends temporary activity hints with updates. Search, read-only commands and image views show Viewing. Tools and edits show Working. Answer items show Replying. A running turn defaults to Thinking. Failed turns and attention requests show concern. Hidden windows sleep. Disconnecting clears the hints.

Only the agent and activity names travel in these hints. They do not contain tool arguments or partial replies and do not change message delivery. Older services can omit them.

Use the settings, chad, flat and glass preview scenes for the picker. Use listening, busy, viewing, doing and replying for the conversation.

## Rebuild gallery bodies

[Chad](chad.json) is an original Open Bot Avatar definition. Each finish uses the renderer in [open-bot-avatar 0.5.2](https://www.npmjs.com/package/open-bot-avatar/v/0.5.2). Seven starter shapes come from this package. The other sixteen come from the [upstream gallery](https://github.com/DominikScholz/open-bot-avatar/tree/e10afe49d46da8ffcc6545f5d6e8ba1de4ea8c5d/gallery). Keep the upstream [MIT notice](LICENSE) with the app.

The optional build uses Node 26 and libwebp 1.6 on macOS. From the repository root run

```sh
crates/app/avatars/regenerate
```

This command checks the public source archives against pinned SHA-256 digests. It downloads Chromium into a temporary directory unless `CHROME` points at a local headless shell. The renderer uses the package's browser-only WebGL code and blocks external requests. It runs once for Chad with SwiftShader and once for the gallery with Metal. The build turns the camera to the right, removes the original eyes and sockets, and adds a colored core behind the translucent glass. Each pack contains 48 static 240 px WebP frames. The Rust app animates the face and tilt at runtime.

Append `--check` for a strict byte comparison without replacing files. Even on the same Mac, Metal can render a few Fluffy pixels differently and cause this comparison to fail. The reference build used Apple M2, Chromium 159.0.8154.6 and libwebp 1.6.0.
