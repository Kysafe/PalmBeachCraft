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
        println!(
            "cargo:rerun-if-changed={}",
            vendor_dir.join(dll).display()
        );
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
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
