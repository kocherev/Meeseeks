use std::path::Path;

#[test]
fn apple_icon_uses_the_opaque_lagoon_light_master() {
    let apple = Path::new(env!("CARGO_MANIFEST_DIR")).join("apple");
    let icon = std::fs::read(apple.join("Icon.png")).unwrap();
    let light = std::fs::read(apple.join("icons/Lagoon.icon/Assets/Light.png")).unwrap();
    assert!(icon == light, "The app icon must match Lagoon Light");

    // PNG IHDR stores width, height, bit depth and color type in that order.
    assert_eq!(&icon[16..20], &1024_u32.to_be_bytes());
    assert_eq!(&icon[20..24], &1024_u32.to_be_bytes());
    assert_eq!(&icon[24..26], &[8, 2], "Expected 8-bit RGB without alpha");
}
