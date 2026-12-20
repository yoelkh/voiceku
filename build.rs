fn main() {
    // Manifest: Common Controls v6 (tampilan modern) untuk UI native.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=voice-changer=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=voice-changer=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
    }
}
