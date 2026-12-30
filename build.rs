fn main() {
    println!(
        "cargo::rustc-check-cfg=cfg(feature, values(\"mobile\", \"stereo-test\", \"startup-test\", \"scroll-test\"))"
    );
    let root = std::path::PathBuf::from(
        std::env::var_os("FFMPEG_DIR").expect("Use task deps and set FFMPEG_DIR"),
    );
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    println!("cargo:rerun-if-changed=src/media.cpp");
    println!("cargo:rerun-if-changed=src/jpeg.cpp");
    println!("cargo:rustc-link-lib=windowscodecs");
    cc::Build::new()
        .cpp(true)
        .flag("/std:c++17")
        .flag("/EHsc")
        .include(root.join("include"))
        .file("src/media.cpp")
        .file("src/jpeg.cpp")
        .compile("media");
    println!(
        "cargo:rustc-link-search=native={}",
        root.join("lib").display()
    );
    for name in [
        "avformat",
        "avcodec",
        "avutil",
        "swscale",
        "swresample",
        "winmm",
        "shell32",
        "user32",
        "gdi32",
        "dxgi",
    ] {
        println!("cargo:rustc-link-lib={name}")
    }
}
