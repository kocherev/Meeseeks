# Meeseeks Studio

Build and run the character preview on a Mac with a GPU, stable Rust and access to the same Rune revision as the Apple app. This crate has its own workspace and lockfile so the Rune patches do not affect the service crates.

```sh
cd crates/studio
cargo run --locked --release
```

The Apple app depends on this crate with default features disabled. This shares the renderer and motion model without the Studio executable or Rune recording tools.

Move the pointer to guide the heads. Drag a head to turn it. Hold an eye to wink or a cheek to blink. Release to reopen. With a head focused, press Left or Right to wink and Space to blink. Compare shows the sleeping and thinking faces and the 76 and 32 point previews. Press a sleeping face to wake it. Reduce Motion disables tracking and automatic blinking.

## Rendering

This ports the Studio path through [Open Bot Avatar](https://github.com/DominikScholz/open-bot-avatar) 0.5.2. The [MIT notice](LICENSE-open-bot-avatar) applies to the port. The source archive is `open-bot-avatar-0.5.2.tgz` from the npm registry, SHA-256 `bee51329d02064d4101b28ebe3143d844ae1cd8e5ca384f15130b6dc866bc270`.

The model is the four cubic curves of Studio's head at depth 10 with the eyes at x = 43 and 57. This implementation is specific to that shape. Studio draws its own raised eyelids, so the material passes have no sockets. It uses no browser or stored views.

- Rust builds the outline, front and side sections, distance fields, surface nets and seeded fibers. The eye textures and crest paths are rasterized at startup.
- Rune provides the window, events, scheduling and GPU device. The embedded WGSL shaders trace Glass and draw the layers and instanced strand ribbons for Fluffy. Flat fills the same outline as Glass with the selected color and skips the shading pass. The portrait pass projects the smile and eyes. A lid change reuses the coat.
- The browser and Rune use different path rasterizers and texture filters. Expect small differences at the silhouette, in individual fibers and around moving lids.

## Verification

Run from this directory in addition to the repository's `make check`.

```sh
cargo fmt --all -- --check
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --release --locked -- --include-ignored
cargo build --release --locked
target/release/meeseeks-studio --scale 1 --scene tilt --snap /tmp/studio-tilt.png
target/release/meeseeks-studio --scene still --script gestures.json --scale 1 \
  --frames 200 --fps 25 --video-fps 25 --video /tmp/studio-gestures.mp4
```

The GPU test starts the executable and reads its snapshots. Omit `-- --include-ignored` for CPU tests only. The fixed scenes are `still`, `working`, `flat`, `turn`, `tilt`, `left`, `half`, `blink`, `wink`, `color` and `compare`. Use `--scene flat` to compare the Flat and Fluffy portraits side by side. The gesture recording runs for eight seconds and includes two held winks, a gaze change and a blink.

At 960 by 740 points the 362 point portraits start at (89, 144) and (509, 144). To compare against the browser, render the same canvas size and angles, composite each canvas over #161719 and compare these crops. Multiply coordinates by the device scale for Retina. Include the union of both silhouettes so a missing edge counts as an error.
