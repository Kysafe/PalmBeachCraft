use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const FFX_DLLS: &[&str] = &[
    "amd_fidelityfx_loader_vk.dll",
    "amd_fidelityfx_upscaler_vk.dll",
];

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()));
    let vendor_dir = manifest_dir.join("vendor").join("amd_fidelityfx");

    println!("cargo:rerun-if-changed=build.rs");
    for dll in FFX_DLLS {
        println!("cargo:rerun-if-changed={}", vendor_dir.join(dll).display());
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    embed_windows_icons(&manifest_dir, Path::new(&out_dir));
    let Some(profile_dir) = Path::new(&out_dir).ancestors().nth(3) else {
        return;
    };

    for dll in FFX_DLLS {
        let src = vendor_dir.join(dll);
        if !src.is_file() {
            println!(
                "cargo:warning=Missing AMD FidelityFX runtime binary at {}",
                src.display()
            );
            continue;
        }

        let dst = profile_dir.join(dll);
        let needs_copy = match (fs::metadata(&src), fs::metadata(&dst)) {
            (Ok(src_meta), Ok(dst_meta)) => src_meta.len() != dst_meta.len(),
            (Ok(_), Err(_)) => true,
            _ => false,
        };

        if needs_copy {
            if let Err(err) = fs::copy(&src, &dst) {
                println!(
                    "cargo:warning=Failed to copy {} to {}: {}",
                    src.display(),
                    dst.display(),
                    err
                );
            }
        }
    }
}

// No new build dependency: use the resource compiler shipped with the Windows SDK
// (MSVC) or MinGW. Link a distinct resource to each binary, never globally.
fn embed_windows_icons(root: &Path, out: &Path) {
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let tool = if let Some(tool) = env::var_os("PBC_RC") {
        PathBuf::from(tool)
    } else if msvc {
        find_windows_rc().unwrap_or_else(|| PathBuf::from("rc.exe"))
    } else {
        PathBuf::from("windres")
    };
    println!("cargo:rerun-if-env-changed=PBC_RC");
    for (binary, icon) in [("palmbeachcraft", "Icon.ico"), ("pbc-server", "ServerIcon.ico")] {
        let icon = root.join("assets/branding").join(icon);
        println!("cargo:rerun-if-changed={}", icon.display());
        let script = out.join(format!("{binary}.rc"));
        let resource = out.join(format!("{binary}.{}", if msvc { "res" } else { "o" }));
        // Forward slashes avoid RC string escape sequences in Windows paths.
        let icon_path = icon.to_string_lossy().replace('\\', "/");
        let encoding = if msvc { "#pragma code_page(65001)\n" } else { "" };
        fs::write(&script, format!("{encoding}1 ICON \"{icon_path}\"\n")).expect("write icon resource script");
        let mut command = std::process::Command::new(&tool);
        if msvc {
            command.arg("/nologo").arg("/fo").arg(&resource).arg(&script);
        } else {
            command.arg("-i").arg(&script).arg("-o").arg(&resource).arg("-O").arg("coff");
        }
        let status = command.status().unwrap_or_else(|err| {
            panic!("Cannot run resource compiler {}: {err}. Install Windows SDK/MinGW or set PBC_RC to its resource compiler.", tool.display())
        });
        assert!(status.success(), "Failed to compile icon for {binary}");
        println!("cargo:rustc-link-arg-bin={binary}={}", resource.display());
    }
}

fn find_windows_rc() -> Option<PathBuf> {
    // Prefer the tool selected by the developer's SDK environment.
    if let Some(path) = env::var_os("PATH") {
        for directory in env::split_paths(&path) {
            let tool = directory.join("rc.exe");
            if tool.is_file() { return Some(tool); }
        }
    }
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)")?)
        .join("Windows Kits/10/bin");
    let mut versions: Vec<_> = fs::read_dir(kits).ok()?.filter_map(Result::ok)
        .map(|entry| entry.path()).collect();
    versions.sort();
    let host = env::var("HOST").unwrap_or_default();
    let arch = if host.starts_with("aarch64") { "arm64" }
        else if host.starts_with("x86_64") { "x64" } else { "x86" };
    versions.into_iter().rev().map(|dir| dir.join(arch).join("rc.exe"))
        .find(|tool| tool.is_file())
}
