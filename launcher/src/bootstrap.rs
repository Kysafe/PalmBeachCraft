//! Per-user Windows bootstrap. Game data and launcher preferences are never removed.
#[cfg(not(windows))]
pub fn install_and_relaunch() -> Result<bool, String> { Ok(false) }

#[cfg(windows)]
pub fn install_and_relaunch() -> Result<bool, String> {
    run().map_err(|e| format!("Nie ukończono instalacji launchera/skrótu: {e}. Nie usuwaj jeszcze pobranego pliku."))
}

#[cfg(windows)]
fn run() -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    use crate::backend;
    use fs2::FileExt;
    use std::{fs::{self, OpenOptions}, process::{Command, Stdio}, os::windows::process::CommandExt};
    let source=std::env::current_exe()?.canonicalize()?;
    let directory=backend::safe(&backend::root(),"Launcher")?;
    fs::create_dir_all(&directory)?;
    let lock_path=backend::safe(&directory,"bootstrap.lock")?;
    let lock=OpenOptions::new().create(true).truncate(false).read(true).write(true).open(lock_path)?;
    lock.try_lock_exclusive().map_err(|_|"Inna kopia launchera wykonuje instalację. Spróbuj ponownie za chwilę.")?;
    let target=backend::safe(&directory,"pbc-launcher.exe")?;
    let installed=target.canonicalize().ok().as_ref()==Some(&source);
    let catalog=backend::safe(&directory,"versions.json")?;
    // Do not overwrite an installed catalog containing the user's release URLs.
    if !catalog.exists() {
        backend::catalog()?; // Validate any catalog shipped beside the downloaded EXE.
        let adjacent=source.with_file_name("versions.json");
        let text=if adjacent.is_file() {fs::read_to_string(adjacent)?} else {include_str!("../versions.json").into()};
        fs::write(&catalog,text)?;
    }
    if !installed {
        let temporary=backend::safe(&directory,"pbc-launcher.new.exe")?;
        let backup=backend::safe(&directory,"pbc-launcher.previous.exe")?;
        // Windows refuses this when the installed launcher is running. Never kill it.
        fs::copy(&source,&temporary)?;
        if fs::read(&source)?!=fs::read(&temporary)? {return Err("Błąd weryfikacji kopii launchera".into())}
        let had_previous=target.exists();
        if backup.exists() {fs::remove_file(&backup)?;}
        if had_previous {fs::rename(&target,&backup).map_err(|e|format!("Zamknij zainstalowany launcher przed aktualizacją: {e}"))?;}
        if let Err(error)=fs::rename(&temporary,&target) {
            if had_previous {let _=fs::rename(&backup,&target);}
            return Err(error.into());
        }
        if backup.exists() {let _=fs::remove_file(backup);}
    }
    let icon=backend::safe(&directory,"NativeIcon.ico")?;
    if !icon.exists() || fs::read(&icon)?!=include_bytes!("../Icon.ico") {fs::write(&icon,include_bytes!("../Icon.ico"))?;}
    // Use Windows' actual Desktop location (including OneDrive/redirection).
    // Fixed script + environment variables: no interpolation of filesystem paths as code.
    let script=r#"
$ErrorActionPreference = 'Stop'
$desktop = [Environment]::GetFolderPath('DesktopDirectory')
if ([string]::IsNullOrWhiteSpace($desktop)) { throw 'Nie znaleziono pulpitu użytkownika.' }
$link = Join-Path $desktop 'PalmBeachCraft Launcher.lnk'
if (-not (Test-Path -LiteralPath $link)) {
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($link)
    $shortcut.TargetPath = $env:PBC_BOOTSTRAP_EXE
    $shortcut.WorkingDirectory = $env:PBC_BOOTSTRAP_DIR
    $shortcut.IconLocation = $env:PBC_BOOTSTRAP_ICON + ',0'
    $shortcut.Description = 'PalmBeachCraft Launcher'
    $shortcut.Save()
}
"#;
    let powershell=std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let result=Command::new(powershell).args(["-NoProfile","-NonInteractive","-ExecutionPolicy","Bypass","-Command",script])
        .env("PBC_BOOTSTRAP_EXE",&target).env("PBC_BOOTSTRAP_DIR",&directory).env("PBC_BOOTSTRAP_ICON",&icon)
        .creation_flags(0x08000000).stdin(Stdio::null()).output()?;
    if !result.status.success() {return Err(String::from_utf8_lossy(&result.stderr).into_owned().into());}
    // Release before starting the child; it will check the same installed files.
    drop(lock);
    if !installed {
        Command::new(&target).current_dir(&directory).creation_flags(0x08000000)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        return Ok(true);
    }
    Ok(false)
}
