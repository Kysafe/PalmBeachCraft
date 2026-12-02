//! Resolve loose runtime files before starting Bevy/background threads.
use std::{
    io,
    path::{Path, PathBuf},
};

fn has_assets(root: &Path) -> bool {
    root.join("assets/shaders/voxel_shader.wesl").is_file()
}

pub fn select_root(exe: &Path, cwd: &Path, override_root: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(root) = override_root {
        if has_assets(&root) {
            return root.canonicalize();
        }
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "PBC_DATA_DIR has no assets/shaders/voxel_shader.wesl: {}",
                root.display()
            ),
        ));
    }
    let parent = exe.parent().unwrap_or(cwd);
    // A portable installation owns its settings/saves, regardless of launcher CWD.
    if has_assets(parent) {
        return parent.canonicalize();
    }
    if has_assets(cwd) {
        return cwd.canonicalize();
    }
    // Development executable in target/release or target/<triple>/release.
    for root in parent.ancestors().skip(1) {
        if root.join("Cargo.toml").is_file() && has_assets(root) {
            return root.canonicalize();
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound,
        "Missing game assets. Copy the complete portable folder, not only the EXE; or set PBC_DATA_DIR to the repository/game folder."))
}

pub fn initialize() -> io::Result<PathBuf> {
    let root = select_root(
        &std::env::current_exe()?,
        &std::env::current_dir()?,
        std::env::var_os("PBC_DATA_DIR").map(PathBuf::from),
    )?;
    std::env::set_current_dir(&root)?;
    eprintln!("PalmBeachCraft data directory: {}", root.display());
    Ok(root.join("assets"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_and_development_roots_and_missing_assets() {
        let root = std::env::temp_dir().join(format!(
            "pbc-path-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = root.join("repo");
        let portable = root.join("portable");
        for dir in [&repo, &portable] {
            std::fs::create_dir_all(dir.join("assets/shaders")).unwrap();
            std::fs::write(dir.join("assets/shaders/voxel_shader.wesl"), "test").unwrap();
        }
        std::fs::write(repo.join("Cargo.toml"), "").unwrap();
        assert_eq!(
            select_root(&portable.join("game.exe"), &repo, None).unwrap(),
            portable.canonicalize().unwrap()
        );
        assert_eq!(
            select_root(&repo.join("target/release/game.exe"), &root, None).unwrap(),
            repo.canonicalize().unwrap()
        );
        assert!(select_root(&root.join("game.exe"), &root, None).is_err());
        assert!(select_root(
            &portable.join("game.exe"),
            &repo,
            Some(root.join("missing"))
        )
        .is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
