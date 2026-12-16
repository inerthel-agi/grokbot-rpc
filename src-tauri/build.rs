fn main() {
    slint_build::compile("ui/app.slint").expect("ui/app.slint failed to compile");
    // Gives the Windows executable its icon in Explorer and the taskbar, and the
    // name Task Manager and the notification settings show instead of the crate's.
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("../assets/app.ico")
        .set("FileDescription", "Grok Bot RPC")
        .set("ProductName", "Grok Bot RPC")
        .compile()
        .expect("the executable icon could not be embedded");
}
