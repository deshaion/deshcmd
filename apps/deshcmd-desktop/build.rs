fn main() -> std::io::Result<()> {
    let icon = "assets/deshcmd.ico";
    println!("cargo:rerun-if-changed={icon}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon(icon)
            .compile_for("deshcmd")?;
    }

    Ok(())
}
