//! Pixel probes from the 362 px browser canvases, in local head coordinates.
use std::{fs, io::Cursor, process::Command};

fn capture(scene: &str, switch: bool) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("studio-{}-{scene}-{switch}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("frame.png");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_meeseeks-studio"));
    cmd.args(["--scale", "1", "--scene", scene, "--snap"])
        .arg(&path);
    let script = dir.join("switch.json");
    if switch {
        fs::write(
            &script,
            r#"{"events":[{"t":0.12,"type":"tap","key":"Compare","hold":0.06}]}"#,
        )
        .unwrap();
        cmd.args(["--frames", "12", "--fps", "25", "--script"])
            .arg(&script);
    }
    let result = cmd.output().unwrap();
    if switch {
        fs::remove_file(script).unwrap();
    }
    let bytes = fs::read(&path);
    if bytes.is_ok() {
        fs::remove_file(&path).unwrap();
    }
    fs::remove_dir(&dir).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut decoder = png::Decoder::new(Cursor::new(bytes.unwrap()))
        .read_info()
        .unwrap();
    let mut frame = vec![0; decoder.output_buffer_size().unwrap()];
    let info = decoder.next_frame(&mut frame).unwrap();
    assert_eq!(
        (info.width, info.height, info.color_type),
        (960, 740, png::ColorType::Rgba)
    );
    frame
}

#[test]
#[ignore = "Requires a working Rune GPU adapter"]
fn eyes_follow_the_volume_and_keep_their_gap_and_contact_shadow() {
    for scene in ["still", "tilt", "half", "blink", "wink"] {
        let frame = capture(scene, false);
        for left in [89, 509] {
            let pixel = |x: usize, y: usize| frame.as_chunks::<4>().0[(144 + y) * 960 + left + x];
            let ivory = |x, y| {
                let [r, g, b, _] = pixel(x, y);
                r > 190 && g > 190 && b > 160
            };
            let columns = |x| (126..245).any(|y| ivory(x, y));
            let edges: Vec<_> = (122..320)
                .filter(|&x| columns(x - 1) != columns(x))
                .collect();
            let expected = if scene == "tilt" {
                [237, 268, 273, 304]
            } else {
                [133, 177, 185, 229]
            };
            assert_eq!(edges.len(), 4, "{scene} {left} {edges:?}");
            for (actual, target) in edges.into_iter().zip(expected) {
                assert!(
                    actual.abs_diff(target) <= 2,
                    "{scene} {left} {actual} vs {target}"
                );
            }
            if scene == "tilt" {
                continue;
            }
            let height = |x| (140..245).filter(|&y| ivory(x, y)).count();
            let expected = match scene {
                "still" => [76, 76],
                "half" => [45, 45],
                "blink" => [9, 9],
                "wink" => [9, 76],
                _ => unreachable!(),
            };
            for (x, h) in [155, 207].into_iter().zip(expected) {
                assert!(height(x).abs_diff(h) <= 3, "{scene} {left} {x}");
            }
            if scene == "blink" {
                let blue = |y| (149..161).map(|x| pixel(x, y)[2] as u32).sum::<u32>() / 12;
                assert!(blue(221) + 12 < blue(230), "closed eye lost its shadow");
            }
        }
    }
}

#[test]
#[ignore = "Requires a working Rune GPU adapter"]
fn compare_keeps_full_size_inside_transition_layers() {
    let frame = capture("still", true);
    for y in [263, 448] {
        for x in [250, 436, 622] {
            let width = (x - 75..x + 75)
                .filter(|&u| frame[(960 * y + u) * 4 + 2] > 130)
                .count();
            assert!(width > 95, "{x},{y} only spans {width} pixels");
        }
    }
}

#[test]
#[ignore = "Requires a working Rune GPU adapter"]
fn working_has_clear_brows_and_a_small_smile_on_both_finishes() {
    let frame = capture("working", false);
    for left in [89, 509] {
        let blue = |x: usize, y: usize| frame.as_chunks::<4>().0[(144 + y) * 960 + left + x][2];
        // Look for dark strokes above the eyes on the 362 px portrait.
        let clear = (145..171).all(|y| (150..266).all(|x| blue(x, y) > 145));
        assert!(clear, "Working has a furrowed brow on panel {left}");
        for x in [179, 235] {
            let height = (160..251)
                .filter(|&y| {
                    let [r, g, b, _] = frame.as_chunks::<4>().0[(144 + y) * 960 + left + x];
                    r > 190 && g > 190 && b > 160
                })
                .count();
            assert!((66..=75).contains(&height), "Working eye height {height}");
        }
        let lip = |x| {
            (249..289)
                .find(|&y| blue(x, y) < 90)
                .expect("visible smile")
        };
        assert!(lip(207) >= 2 + lip(188).max(lip(226)), "both corners lift");
    }
}

#[test]
#[ignore = "Requires a working Rune GPU adapter"]
fn flat_uses_the_selected_solid_color_and_keeps_the_tuft_and_eyes() {
    let frame = capture("flat", false);
    let pixel = |x: usize, y: usize| frame.as_chunks::<4>().0[(144 + y) * 960 + 89 + x];
    for y in 170..223 {
        for x in 100..132 {
            let [r, g, b, _] = pixel(x, y);
            assert!(
                r.abs_diff(31) < 3 && g.abs_diff(124) < 3 && b.abs_diff(242) < 3,
                "expected palette blue at {x}, {y}, got {r}, {g}, {b}"
            );
        }
    }
    let orange = (15..105)
        .filter(|&y| {
            (140..250).any(|x| {
                let [r, g, b, _] = pixel(x, y);
                r > 234 && g < 150 && b < 60
            })
        })
        .count();
    assert!(orange > 44, "missing orange tuft");
    for x in [179, 235] {
        let [r, g, b, _] = pixel(x, 204);
        assert!(r > 190 && g > 190 && b > 160, "missing eye at {x}");
    }
}
