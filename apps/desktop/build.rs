fn main() {
    let dir = "../../platform/macos/native";
    println!("cargo:rerun-if-changed={dir}");
    println!("cargo:rerun-if-changed=../../platform/macos/driver/Protocol.h");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let mut sound = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_VISUAL_TEST").is_some() {
            sound.define("MM_VISUAL_TEST", None);
        }
        sound
            .file(format!("{dir}/Sound.c"))
            .flag("-Wno-unused-parameter")
            .flag("-std=gnu11")
            .compile("sound");
        let mut shell = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_VISUAL_TEST").is_some() {
            shell.define("MM_VISUAL_TEST", None);
        }
        shell
            .file(format!("{dir}/Shell.m"))
            .file(format!("{dir}/Pacing.m"))
            .flag("-Wno-unused-parameter")
            .flag("-fobjc-arc")
            .compile("shell");
        for library in [
            "AppKit",
            "ServiceManagement",
            "CoreGraphics",
            "CoreAudio",
            "AudioToolbox",
            "AudioUnit",
            "Foundation",
            "AVFoundation",
            "Security",
        ] {
            println!("cargo:rustc-link-lib=framework={library}");
        }
    }
}
