//! Embeds the app icon and version details into the Windows executable, so
//! Explorer, the taskbar and the installer show Ferrite's icon. Other
//! targets take their icon from the `.desktop` file (Linux) or the `.app`
//! bundle (macOS), so nothing happens there.

fn main() {
    println!("cargo:rerun-if-changed=../assets/icons/ferrite.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../assets/icons/ferrite.ico")
        .set("ProductName", "Ferrite")
        .set("FileDescription", "Ferrite Minecraft launcher");
    if let Err(why) = res.compile() {
        // A missing resource compiler only loses the icon; the program
        // itself still builds and runs.
        println!("cargo:warning=could not embed the Windows icon: {why}");
    }
}
