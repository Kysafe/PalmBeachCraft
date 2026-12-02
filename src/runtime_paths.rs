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

/// Compact numeric version folder requested by the launcher layout.
pub fn version_folder(version: &str) -> io::Result<String> {
    if version.is_empty()
        || version
            .split('.')
            .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Version must contain numeric components separated by dots",
        ));
    }
    Ok(version.replace('.', ""))
}

fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    use std::io::Read;
    if !b.is_file() || std::fs::metadata(a)?.len() != std::fs::metadata(b)?.len() {
        return Ok(false);
    }
    let mut a = std::io::BufReader::new(std::fs::File::open(a)?);
    let mut b = std::io::BufReader::new(std::fs::File::open(b)?);
    let mut left = [0; 65536];
    let mut right = [0; 65536];
    loop {
        let n = a.read(&mut left)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(false);
        }
    }
}

fn copy_tree(source: &Path, target: &Path, replace: bool) -> io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let destination = target.join(entry.file_name());
        // Do not follow user-created links outside the data tree.
        if kind.is_symlink()
            || std::fs::symlink_metadata(&destination).is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Symbolic links are not supported in installed resources",
            ));
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &destination, replace)?;
        } else if kind.is_file()
            && (!destination.exists() || (replace && !same_content(&entry.path(), &destination)?))
        {
            std::fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

pub fn install_version(
    source: Option<&Path>,
    appdata: &Path,
    version: &str,
) -> io::Result<PathBuf> {
    let target = appdata
        .join("PalmbeachCraft")
        .join(version_folder(version)?);
    std::fs::create_dir_all(&target)?;
    let marker = target.join(".game-version");
    if marker.exists() && std::fs::read_to_string(&marker)?.trim() != version {
        // Removing dots is not injective (0.11 vs 0.1.1). Never merge such installs.
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("Version folder collision at {}", target.display()),
        ));
    }
    if let Some(source) = source {
        if source.canonicalize()? != target.canonicalize()? {
            copy_tree(&source.join("assets"), &target.join("assets"), true)?;
            for dir in ["resourcepacks", "mods", "inactive-shaderpacks", "licenses"] {
                if source.join(dir).is_dir() {
                    copy_tree(&source.join(dir), &target.join(dir), false)?;
                }
            }
            for file in ["settings.json", "LICENSE"] {
                if source.join(file).is_file() && !target.join(file).exists() {
                    std::fs::copy(source.join(file), target.join(file))?;
                }
            }
        }
    }
    if !has_assets(&target) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "First launch requires the complete asset package beside the EXE or in the repository",
        ));
    }
    for dir in [
        "resourcepacks",
        "mods",
        "inactive-shaderpacks",
        "saves",
        "screenshots",
        "debug_reports",
        "benchmark-results",
    ] {
        std::fs::create_dir_all(target.join(dir))?;
    }
    std::fs::write(marker, version)?;
    target.canonicalize()
}

pub fn initialize() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let cwd = std::env::current_dir()?;
    let override_root = std::env::var_os("PBC_DATA_DIR").map(PathBuf::from);
    let root = if override_root.is_some() {
        // Explicit developer override bypasses installation.
        select_root(&exe, &cwd, override_root)?
    } else {
        #[cfg(target_os = "windows")]
        {
            let appdata = std::env::var_os("APPDATA")
                .filter(|s| !s.is_empty())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
            let source = select_root(&exe, &cwd, None).ok();
            install_version(
                source.as_deref(),
                Path::new(&appdata),
                env!("CARGO_PKG_VERSION"),
            )?
        }
        #[cfg(not(target_os = "windows"))]
        {
            select_root(&exe, &cwd, None)?
        }
    };
    if root.join(".install-incomplete").exists() {
        return Err(io::Error::new(io::ErrorKind::Other,
            "Installation is incomplete. Use Install/Repair in the launcher before starting the game."));
    }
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
    #[test]
    fn version_mapping_and_install_preserve_user_data() {
        assert_eq!(version_folder("0.1").unwrap(), "01");
        assert_eq!(version_folder("0.11").unwrap(), "011");
        assert_eq!(version_folder("0.1.0").unwrap(), "010");
        assert!(version_folder("../x").is_err());
        let temp = std::env::temp_dir().join(format!(
            "pbc-install-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let source = temp.join("source");
        std::fs::create_dir_all(source.join("assets/shaders")).unwrap();
        std::fs::write(source.join("assets/shaders/voxel_shader.wesl"), "old").unwrap();
        std::fs::write(source.join("settings.json"), "default").unwrap();
        let root = install_version(Some(&source), &temp.join("appdata"), "0.11").unwrap();
        assert!(root.ends_with("PalmbeachCraft/011"));
        std::fs::write(root.join("settings.json"), "user").unwrap();
        std::fs::write(root.join("saves/world.dat"), "save").unwrap();
        std::fs::write(source.join("assets/shaders/voxel_shader.wesl"), "new").unwrap();
        install_version(Some(&source), &temp.join("appdata"), "0.11").unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("assets/shaders/voxel_shader.wesl")).unwrap(),
            "new"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("settings.json")).unwrap(),
            "user"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("saves/world.dat")).unwrap(),
            "save"
        );
        assert_eq!(
            install_version(None, &temp.join("appdata"), "0.11").unwrap(),
            root
        );
        assert!(install_version(None, &temp.join("appdata"), "0.1.1").is_err());
        std::fs::remove_dir_all(temp).unwrap();
    }
}
