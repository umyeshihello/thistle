//! Gives the Windows program its icon and version.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // The system this is built for, which can differ from the one it runs on.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        resource.set("ProductName", "Thistle").set("FileDescription", "Thistle");
        resource.compile().expect("could not add the icon");
    }
}
