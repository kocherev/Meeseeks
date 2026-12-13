//! Pixel probes from the 362 px browser canvases, in local head coordinates.
use std::{fs, io::Cursor, process::Command};

fn capture(scene: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("studio-{}-{scene}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("frame.png");
    let result = Command::new(env!("CARGO_BIN_EXE_meeseeks-studio"))
        .args(["--scale", "1", "--scene", scene, "--snap"])
        .arg(&path)
        .output()
        .unwrap();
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
        let frame = capture(scene);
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
