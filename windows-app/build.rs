fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/linkjet.ico");
    println!("cargo:rerun-if-env-changed=LINKJET_APP_VERSION");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ver = std::env::var("LINKJET_APP_VERSION")
            .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/linkjet.ico");
        res.set("CompanyName", "Sumit Solanki");
        res.set("ProductName", "LinkJet");
        res.set("FileDescription", "LinkJet - Ultra-Fast LAN File Transfer");
        res.set("LegalCopyright", "Copyright (c) 2026 Sumit Solanki");
        res.set("OriginalFilename", "linkjet.exe");
        res.set("FileVersion", &ver);
        res.set("ProductVersion", &ver);
        res.compile().expect("failed to compile Windows PE resources");
    }
}
