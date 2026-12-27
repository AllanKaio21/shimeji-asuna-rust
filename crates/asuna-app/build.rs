//! Embeds `asuna.ico` into the Windows executable when a resource compiler (`rc.exe`) is available.

fn main() {
    println!("cargo:rerun-if-changed=../../asuna.ico");

    #[cfg(windows)]
    {
        let icon_path = std::path::Path::new("../../asuna.ico");
        if icon_path.is_file() {
            let mut res = winres::WindowsResource::new();
            res.set_icon("../../asuna.ico");
            if let Err(err) = res.compile() {
                println!("cargo:warning=Could not embed asuna.ico (non-fatal): {err}");
            }
        }
    }
}
