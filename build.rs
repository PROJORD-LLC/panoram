// Embeds the Panoram icon and version info into the Windows executable.
fn main() {
    println!("cargo:rerun-if-changed=assets/panoram.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/panoram.ico")
            .set("ProductName", "Panoram")
            .set("FileDescription", "Panoram: hands-free voice control for your PC")
            .set("CompanyName", "PROJORD LLC")
            .set("LegalCopyright", "Copyright (c) 2026 PROJORD LLC. MIT License.");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the app icon: {e}");
        }
    }
}
