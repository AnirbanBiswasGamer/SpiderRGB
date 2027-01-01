fn main() {
    println!("cargo:rerun-if-changed=../Assets/SpiderRGB.ico");
    println!("cargo:rerun-if-changed=../Assets/SpiderRGB.png");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../Assets/SpiderRGB.ico");
        res.set_manifest_file("app.manifest");
        res.set("FileDescription", "SpiderRGB Studio");
        res.set("ProductName", "SpiderRGB Studio");
        res.set("OriginalFilename", "SpiderRGB.exe");
        res.compile().expect("failed to compile Windows resources");
    }
}
