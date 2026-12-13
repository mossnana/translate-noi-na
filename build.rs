use std::env;
use std::process::Command;

fn link_apple_runtime() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let output = Command::new("clang")
        .arg("--print-resource-dir")
        .output()
        .expect("install the Xcode command line tools");
    let resources = String::from_utf8(output.stdout).unwrap();
    println!(
        "cargo:rustc-link-search=native={}/lib/darwin",
        resources.trim()
    );
    println!("cargo:rustc-link-lib=static=clang_rt.osx");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    link_apple_runtime();
}
