use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    slint_build::compile("ui/dashboard.slint").expect("Slint build failed");

    println!("cargo:rerun-if-changed=src/drm_dpms.c");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj = out_dir.join("drm_dpms.o");
    let lib = out_dir.join("libdrm_dpms.a");

    let status = Command::new("cc")
        .args([
            "-O2",
            "-Wall",
            "-fPIC",
            "-I/usr/include/libdrm",
            "-c",
            "src/drm_dpms.c",
            "-o",
        ])
        .arg(&obj)
        .status()
        .expect("failed to invoke cc");
    assert!(status.success(), "cc failed on drm_dpms.c");

    let status = Command::new("ar")
        .args(["crs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar");
    assert!(status.success(), "ar failed on libdrm_dpms.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=drm_dpms");
    println!("cargo:rustc-link-lib=dylib=drm");
}
