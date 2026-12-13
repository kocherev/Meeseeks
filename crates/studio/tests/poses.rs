use meeseeks_studio::{Face, Mode};

#[test]
fn portraits_face_right_and_respond_to_every_activity() {
    for gallery in [false, true] {
        let mut poses = std::collections::HashSet::new();
        for (key, mode) in Mode::ALL.into_iter().enumerate() {
            assert_eq!(mode as usize, key);
            let mut face = if gallery {
                Face::on_body(mode, [43., 63., 0.76])
            } else {
                Face::portrait(mode)
            };
            face.update(1., 1.);
            assert!(face.angle[0] > 0., "{mode:?} should face right");
            assert_eq!(face.angle[0], Face::portrait(mode).angle[0]);
            assert!(face.angle[0].abs() < 0.55);
            assert!(poses.insert(face.angle.map(f32::to_bits)));
            assert_eq!(face.lids[0].value, f32::from(mode == Mode::Sleep));
            for width in [28., 44., 62., 76.] {
                let eyes = face.eyes(width);
                let middle = (eyes.center(0)[0] + eyes.center(1)[0]) * 0.5;
                assert!(middle > eyes.pivot[0], "{mode:?} has turned away");
                for side in 0..2 {
                    let center = eyes.center(side);
                    assert_eq!(eyes.hit(center), Some(side));
                    if gallery {
                        assert!((36.0..61.0).contains(&center[0]));
                        assert!((54.0..65.0).contains(&center[1]));
                    }
                }
            }
        }
    }
}
