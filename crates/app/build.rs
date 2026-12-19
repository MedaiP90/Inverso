//! Adds the app icon and the version info to `inverso.exe` on Windows.
//! Windows builds natively only, so the host check is the target check.

const ICON: &str = "../../packaging/windows/io.github.MedaiP90.Inverso.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    #[cfg(windows)]
    {
        // The resource compiler runs in another folder, so it needs an absolute path.
        let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(ICON);
        // The other version fields come from Cargo.toml.
        winresource::WindowsResource::new()
            .set_icon(icon.to_str().expect("the icon path is not UTF-8"))
            .set("ProductName", "Inverso")
            .set("FileDescription", "Inverso")
            .compile()
            .expect("cannot embed the Windows resources");
    }
}
