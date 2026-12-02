// Explorer reads PE resources, not the icon set on the running egui window.
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Icon.ico");
    println!("cargo:rerun-if-env-changed=PBC_RC");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("build output directory"));
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let compiler = env::var_os("PBC_RC").map(PathBuf::from).unwrap_or_else(|| {
        if msvc { find_windows_rc().unwrap_or_else(|| PathBuf::from("rc.exe")) }
        else { PathBuf::from("windres") }
    });
    let icon = root.join("Icon.ico");
    assert!(icon.is_file(), "Missing launcher/Icon.ico");
    let icon = icon.to_string_lossy().replace('\\', "/");
    let script = out.join("launcher-icon.rc");
    let resource = out.join(if msvc { "launcher-icon.res" } else { "launcher-icon.o" });
    let encoding = if msvc { "#pragma code_page(65001)\n" } else { "" };
    fs::write(&script, format!("{encoding}1 ICON \"{icon}\"\n"))
        .expect("write launcher icon resource");
    let mut command = Command::new(&compiler);
    if msvc {
        command.arg("/nologo").arg("/fo").arg(&resource).arg(&script);
    } else {
        command.arg("-i").arg(&script).arg("-o").arg(&resource).arg("-O").arg("coff");
    }
    let status = command.status().unwrap_or_else(|error| {
        panic!("Cannot run {}: {error}. Install Windows SDK/MinGW or set PBC_RC to the resource compiler.", compiler.display())
    });
    assert!(status.success(), "Launcher icon resource compilation failed");
    println!("cargo:rustc-link-arg-bin=pbc-launcher={}", resource.display());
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
