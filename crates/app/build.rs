use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return;
    }
    println!("cargo:rerun-if-changed=apple/Dictation.swift");
    let simulator = env::var("TARGET").unwrap().ends_with("-sim");
    let (sdk, suffix) = if simulator {
        ("iphonesimulator", "-simulator")
    } else {
        ("iphoneos", "")
    };
    let locate = |args: &[&str]| {
        let output = Command::new("xcrun")
            .args(["--sdk", sdk])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "Cannot locate the iOS toolchain");
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    };
    let root = locate(&["--show-sdk-path"]);
    let swift = locate(&["--find", "swiftc"]);
    let object = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("Dictation.o");
    let status = Command::new(&swift)
        .arg("-sdk")
        .arg(&root)
        .args([
            "-target",
            &format!("arm64-apple-ios17.0{suffix}"),
            "-O",
            "-parse-as-library",
            "-emit-object",
            "apple/Dictation.swift",
            "-o",
        ])
        .arg(&object)
        .status()
        .unwrap();
    assert!(status.success(), "Cannot compile the speech adapter");
    let libs = swift.parent().unwrap().join("../lib/swift").join(sdk);
    println!("cargo:rustc-link-search=native={}", libs.display());
    println!(
        "cargo:rustc-link-search=native={}",
        root.join("usr/lib/swift").display()
    );
    println!("cargo:rustc-link-arg={}", object.display());
}
