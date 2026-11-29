// The runtime icon (main.rs) covers the running window; this puts the same icon in the .exe
// resource so Explorer, the taskbar button and Alt+Tab show it before and after launch.
fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        if let Err(e) = res.compile() {
            // A missing resource compiler must not break the build; the runtime icon still applies.
            println!("cargo:warning=icon resource not embedded: {e}");
        }
    }
}
