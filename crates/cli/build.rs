const DELAYED: &[&str] = &[
    "api-ms-win-core-winrt-error-l1-1-0.dll",
    "api-ms-win-core-winrt-l1-1-0.dll",
    "api-ms-win-shcore-scaling-l1-1-1.dll",
    "combase.dll",
    "comctl32.dll",
    "d3d11.dll",
    "dcomp.dll",
    "dwmapi.dll",
    "dwrite.dll",
    "dxgi.dll",
    "gdi32.dll",
    "icuuc.dll",
    "imm32.dll",
    "ole32.dll",
    "oleaut32.dll",
    "pdh.dll",
    "shell32.dll",
    "uiautomationcore.dll",
    "user32.dll",
    "userenv.dll",
    "winmm.dll",
];

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();

    if !target.ends_with("windows-msvc") {
        return;
    }

    for dll in DELAYED {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
    }

    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}
