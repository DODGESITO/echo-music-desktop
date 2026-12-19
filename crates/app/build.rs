fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("compile Slint UI");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon.ico")
            .set("ProductName", "Echo Music")
            .set("FileDescription", "Echo Music")
            .set("CompanyName", "Echo Music")
            .set("OriginalFilename", "EchoMusic.exe");
        res.compile().expect("Windows resources (icon)");
    }
}
