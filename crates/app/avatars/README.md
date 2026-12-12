# Chad and the gallery

[Chad](chad.json) is an original Open Bot Avatar definition. Each finish uses the renderer in [open-bot-avatar 0.5.2](https://www.npmjs.com/package/open-bot-avatar/v/0.5.2). Seven starter shapes come from this package. The other sixteen come from the [upstream gallery](https://github.com/DominikScholz/open-bot-avatar/tree/e10afe49d46da8ffcc6545f5d6e8ba1de4ea8c5d/gallery). Keep the upstream [MIT notice](LICENSE) with the app.

Rune loads the selected WebP directly from the bundled character pack. The first frame holds for 4.49 seconds, then the eyes close for 110 milliseconds. The picker and Reduce Motion use a single frame. The thinking pose uses a separate render and a native tilt. No web view or shader compiler runs in the app.

## Regenerate

Ordinary builds use the checked-in packs. To change the art, use Node 26, libwebp 1.6 and FFmpeg 9 on macOS. From the repository root run

```sh
crates/app/avatars/regenerate
```

This command checks the public source archives against pinned SHA-256 digests. It downloads Chromium into a temporary directory unless `CHROME` points at a local headless shell. The renderer uses the package's browser-only WebGL code and blocks external requests. It runs once for Chad with SwiftShader and once for the gallery with Metal. Both use the same palette and materials.

Append `--check` for a strict byte comparison without replacing files. Even on the same Mac, Metal can render a few Fluffy pixels differently and cause this comparison to fail. Inspect the appearance picker in all three finishes before accepting a change. The reference build used Apple M2, Chromium 159.0.8154.6, libwebp 1.6.0 and FFmpeg 9.0.2.
