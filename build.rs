fn main() {
    println!("cargo:rerun-if-changed=native.m");
    println!("cargo:rerun-if-changed=quit.m");
    println!("cargo:rerun-if-changed=continuity.m");
    cc::Build::new().files(["native.m", "quit.m", "continuity.m"]).flag("-fobjc-arc").flag("-fblocks").compile("scanner");
    for framework in ["AppKit","AVFoundation","CoreMedia","CoreVideo","CoreGraphics","CoreImage","ImageIO","Vision","UniformTypeIdentifiers"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
