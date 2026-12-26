use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=macos/macos_inject.m");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        other => panic!("unsupported macOS architecture: {other:?}"),
    };
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"))
        .join("libgodot_runtime_macos_inject.dylib");

    run(Command::new("clang")
        .args([
            "-dynamiclib",
            "-fobjc-arc",
            "-framework",
            "AppKit",
            "-framework",
            "ApplicationServices",
            "-arch",
            arch,
            "-o",
        ])
        .arg(&output)
        .arg("macos/macos_inject.m"));
    run(Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&output));
    println!(
        "cargo:rustc-env=GODOT_RUNTIME_MCP_INJECT_DYLIB={}",
        output.display()
    );
}

fn run(command: &mut Command) {
    let result = command
        .output()
        .unwrap_or_else(|e| panic!("failed to run {command:?}: {e}"));
    assert!(
        result.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}
