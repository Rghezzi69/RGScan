// SPDX-License-Identifier: GPL-3.0-or-later
// Compiles the Slint UI with the Fluent style on every platform, as RGView does. On Windows it
// also puts the version information into rgscan.exe. The icon follows in Phase 6.

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/main.slint", config).expect("Slint UI failed to compile");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

fn windows_resources() {
    let version = env!("CARGO_PKG_VERSION");
    let mut parts = version.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    let packed = (parts.next().unwrap_or(0) << 48)
        | (parts.next().unwrap_or(0) << 32)
        | (parts.next().unwrap_or(0) << 16);
    let mut res = winresource::WindowsResource::new();
    res.set("ProductName", "RGScan")
        .set("FileDescription", "RGScan")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set("InternalName", "rgscan")
        .set("OriginalFilename", "rgscan.exe")
        .set(
            "LegalCopyright",
            "Copyright © 2026 the RGScan authors. Licensed under GPL-3.0-or-later.",
        )
        .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed)
        .set_language(0x0c09); // English (Australia)
    res.compile().expect("Windows resources (version information) failed to compile");
}
