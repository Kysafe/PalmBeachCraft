use directories::BaseDirs;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::{self, File, OpenOptions}, io::Read, path::{Path, PathBuf}, sync::mpsc::SyncSender, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
#[derive(Clone, Deserialize, Serialize)]
pub struct Catalog { pub versions: Vec<Version> }
#[derive(Clone, Deserialize, Serialize)]
pub struct Version { pub id: String, pub label: String, pub source: Source }
#[derive(Clone, Deserialize, Serialize)]
pub struct Source { pub repository: String, #[serde(rename="ref")] pub branch: String, pub binaries: Binaries }
#[derive(Clone, Deserialize, Serialize)]
pub struct Binaries { #[serde(rename="type")] pub kind: String, pub url: Option<String>, pub sha256: Option<String> }
#[derive(Clone)]
pub struct Install { pub version: Version, pub cloud: bool, pub local_exes: bool, pub binaries: PathBuf, pub resources: PathBuf }
pub enum Event { Status(String), Installed(std::result::Result<(), String>), Log(String), Exited(String) }
pub fn root() -> PathBuf {
    let base = BaseDirs::new().expect("No user data directory");
    base.data_dir().join("PalmbeachCraft")
}
pub fn folder(id: &str) -> Result<String> {
    if id == "latest" { return Ok(id.into()) }
    if id.is_empty() || id.split('.').any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) { return Err("Invalid version ID".into()) }
    Ok(id.replace('.', ""))
}
pub fn target(id: &str) -> Result<PathBuf> { Ok(root().join(folder(id)?)) }
pub fn catalog() -> Result<Catalog> {
    let adjacent = std::env::current_exe()?.with_file_name("versions.json");
    let text = if adjacent.is_file() { fs::read_to_string(adjacent)? } else { include_str!("../versions.json").into() };
    let c: Catalog = serde_json::from_str(&text)?;
    if c.versions.is_empty() { return Err("Empty catalog".into()) }
    let mut folders = std::collections::HashSet::new();
    for v in &c.versions { if !folders.insert(folder(&v.id)?) { return Err("Version folder collision".into()) } }
    Ok(c)
}
pub fn exe(name: &str) -> String { format!("{name}{}", std::env::consts::EXE_SUFFIX) }
pub fn ready(v: &Version) -> bool {
    let Ok(p) = target(&v.id) else { return false };
    !p.join(".install-incomplete").exists() && p.join(exe("palmbeachcraft")).is_file()
        && p.join(exe("pbc-server")).is_file() && p.join("assets/shaders/voxel_shader.wesl").is_file()
        && fs::read_to_string(p.join(".native-installed")).ok().as_deref() == Some(v.id.as_str())
}
pub fn lock(id: &str) -> Result<File> {
    let dir = root().join("Launcher/locks"); fs::create_dir_all(&dir)?;
    let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dir.join(format!("{}.lock", folder(id)?)))?;
    file.try_lock_exclusive().map_err(|_| "This version is running or installing in another native launcher")?;
    Ok(file)
}
pub fn safe(root: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.contains(['\\', ':']) { return Err("Unsafe path".into()) }
    let mut p = root.to_path_buf();
    for part in name.split('/') {
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        if part.is_empty() || part == "." || part == ".." || part.ends_with(['.', ' '])
            || part.chars().any(|c| c.is_control() || "<>\"|?*".contains(c))
            || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || (stem.len()==4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit()) { return Err("Unsafe path component".into()) }
        p.push(part);
    }
    for ancestor in p.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            if meta.file_type().is_symlink() { return Err("Symlinks are not supported in installation paths".into()) }
            #[cfg(windows)] { use std::os::windows::fs::MetadataExt; if meta.file_attributes() & 0x400 != 0 { return Err("Junctions are not supported".into()) } }
        }
    }
    Ok(p)
}
fn hash(p: &Path) -> Result<Vec<u8>> {
    let mut f=File::open(p)?; let mut h=Sha256::new(); let mut buf=[0u8;65536];
    loop { let n=f.read(&mut buf)?; if n==0 { break } h.update(&buf[..n]); } Ok(h.finalize().to_vec())
}
fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder().https_only(true).user_agent("PalmBeachCraft-Launcher")
        .connect_timeout(Duration::from_secs(30)).timeout(Duration::from_secs(600)).build()?)
}
fn download(url: &str, path: &Path) -> Result<()> {
    let response=client()?.get(url).send()?.error_for_status()?;
    const LIMIT: u64 = 2*1024*1024*1024;
    if response.content_length().unwrap_or(0)>LIMIT { return Err("Download exceeds 2 GiB".into()) }
    let n=std::io::copy(&mut response.take(LIMIT+1), &mut File::create(path)?)?;
    if n>LIMIT { return Err("Download exceeds 2 GiB".into()) } Ok(())
}
fn extract(path: &Path, out: &Path, repo: bool) -> Result<()> {
    let mut zip=zip::ZipArchive::new(File::open(path)?)?;
    let mut seen=std::collections::HashSet::new(); let mut total=0u64;
    if zip.len()>100000 { return Err("Too many ZIP entries".into()) }
    for i in 0..zip.len() {
        let mut entry=zip.by_index(i)?; if entry.is_dir() { continue }
        let full=entry.name().to_owned();
        let name=if repo { full.split_once('/').map(|(_,s)|s).unwrap_or("") } else { &full };
        let mapped=if repo {
            if name=="vendor/amd_fidelityfx/LICENSE.txt" { "licenses/AMD-FidelityFX.txt".to_owned() }
            else if cfg!(windows) && ["vendor/amd_fidelityfx/amd_fidelityfx_loader_vk.dll","vendor/amd_fidelityfx/amd_fidelityfx_upscaler_vk.dll"].contains(&name) { name.rsplit('/').next().unwrap().into() }
            else if ["assets/","licenses/","resourcepacks/","mods/","inactive-shaderpacks/"].iter().any(|p|name.starts_with(p)) || ["LICENSE","README.md"].contains(&name) { name.into() }
            else { continue }
        } else if [exe("palmbeachcraft"),exe("pbc-server")].iter().any(|n|n==name) { name.into() } else { continue };
        if !seen.insert(mapped.to_lowercase()) { return Err("Duplicate ZIP entry".into()) }
        if entry.unix_mode().map(|m|m & 0o170000 == 0o120000).unwrap_or(false) { return Err("ZIP symlink rejected".into()) }
        total=total.checked_add(entry.size()).ok_or("ZIP size overflow")?;
        if total>8*1024*1024*1024 { return Err("Unpacked ZIP exceeds 8 GiB".into()) }
        let dst=safe(out,&mapped)?; fs::create_dir_all(dst.parent().unwrap())?;
        if fs2::available_space(out)? < entry.size()+64*1024*1024 { return Err("Insufficient disk space".into()) }
        let declared=entry.size(); let count=std::io::copy(&mut (&mut entry).take(declared+1), &mut File::create(dst)?)?;
        if count!=declared { return Err("Invalid ZIP size".into()) }
    } Ok(())
}
fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    safe(src, "__path_check")?;
    if fs::symlink_metadata(src)?.file_type().is_symlink() { return Err("Source symlink rejected".into()) }
    if src.is_dir() { fs::create_dir_all(dst)?; for e in fs::read_dir(src)? { let e=e?; copy_tree(&e.path(), &safe(dst,&e.file_name().to_string_lossy())?)?; } }
    else { fs::create_dir_all(dst.parent().unwrap())?; fs::copy(src,dst)?; } Ok(())
}
fn files(root: &Path, path: &Path, out: &mut Vec<String>) -> Result<()> {
    for e in fs::read_dir(path)? { let p=e?.path(); if p.is_dir() { files(root,&p,out)? } else { out.push(p.strip_prefix(root)?.to_string_lossy().replace('\\',"/")); } } Ok(())
}
struct Scratch(PathBuf);
impl Drop for Scratch { fn drop(&mut self) { let _=fs::remove_dir_all(&self.0); } }
pub fn install(job: Install, tx: &SyncSender<Event>) -> Result<()> {
    let _lock=lock(&job.version.id)?; let dest=target(&job.version.id)?;
    safe(&root(), &folder(&job.version.id)?)?;
    let scratch=Scratch(root().join(format!(".native-stage-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos())));
    fs::create_dir(&scratch.0)?; let package=scratch.0.join("package"); fs::create_dir(&package)?;
    let status=|s: &str| { let _=tx.send(Event::Status(s.into())); };
    let mut commit=String::new();
    // Fail before downloading large resources when test binaries are missing.
    if !job.cloud || job.local_exes {
        for name in [exe("palmbeachcraft"), exe("pbc-server")] {
            if !safe(&job.binaries,&name)?.is_file() { return Err(format!("Missing {name}: select a folder with both native game binaries").into()) }
        }
    } else if job.version.source.binaries.kind != "https-zip" {
        return Err("Brak wydania cloud. Skonfiguruj ZIP HTTPS lub użyj lokalnych binariów do testów.".into());
    }
    if job.cloud {
        status("Pobieranie zasobów GitHub…");
        let src=&job.version.source;
        if src.repository.split('/').count()!=2 || !src.repository.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b)) { return Err("Invalid repository".into()) }
        let mut url=reqwest::Url::parse(&format!("https://api.github.com/repos/{}/commits/",src.repository))?;
        url.path_segments_mut().map_err(|_|"Invalid URL")?.pop_if_empty().push(&src.branch);
        let data:serde_json::Value=client()?.get(url).send()?.error_for_status()?.json()?;
        commit=data["sha"].as_str().ok_or("Missing GitHub commit")?.into();
        if commit.len()!=40 || !commit.bytes().all(|b|b.is_ascii_hexdigit()) { return Err("Invalid commit".into()) }
        let archive=scratch.0.join("resources.zip");
        download(&format!("https://codeload.github.com/{}/zip/{commit}",src.repository), &archive)?;
        extract(&archive,&package,true)?;
    } else {
        status("Kopiowanie lokalnych zasobów…");
        for name in ["assets","licenses","resourcepacks","mods","inactive-shaderpacks","LICENSE","README.md"] {
            let p=safe(&job.resources,name)?; if p.exists() { copy_tree(&p,&package.join(name))?; }
        }
        if cfg!(windows) { for dll in ["amd_fidelityfx_loader_vk.dll","amd_fidelityfx_upscaler_vk.dll"] {
            let p=job.binaries.join(dll); let p=if p.is_file() { p } else { job.resources.join("vendor/amd_fidelityfx").join(dll) };
            copy_tree(&p,&package.join(dll))?;
        } }
    }
    if !job.cloud && cfg!(windows) {
        let license=job.resources.join("vendor/amd_fidelityfx/LICENSE.txt");
        if license.is_file() { copy_tree(&license,&package.join("licenses/AMD-FidelityFX.txt"))?; }
    }
    if job.cloud && !job.local_exes {
        status("Pobieranie paczki binarnej HTTPS…"); let b=&job.version.source.binaries;
        if b.kind!="https-zip" { return Err("Brak wydania cloud. Skonfiguruj ZIP HTTPS w versions.json lub zaznacz lokalne EXE do testów.".into()) }
        let expected=b.sha256.as_deref().ok_or("Missing SHA256")?;
        if expected.len()!=64 || !expected.bytes().all(|b|b.is_ascii_hexdigit()) { return Err("Invalid SHA256".into()) }
        let p=scratch.0.join("binaries.zip"); download(b.url.as_deref().ok_or("Missing release URL")?,&p)?;
        let actual=hash(&p)?.iter().map(|b|format!("{b:02x}")).collect::<String>();
        if !actual.eq_ignore_ascii_case(expected) { return Err("ZIP checksum mismatch (Drive may have returned HTML)".into()) } extract(&p,&package,false)?;
    } else { for name in [exe("palmbeachcraft"),exe("pbc-server")] { copy_tree(&safe(&job.binaries,&name)?, &package.join(name))?; } }
    let mut required=vec![exe("palmbeachcraft"),exe("pbc-server"),"assets/shaders/voxel_shader.wesl".into()];
    if cfg!(windows) { required.extend(["amd_fidelityfx_loader_vk.dll".into(),"amd_fidelityfx_upscaler_vk.dll".into()]); }
    for name in required { if !package.join(name).is_file() { return Err("Incomplete game package".into()) } }
    fs::create_dir_all(&dest)?;
    let marker=safe(&dest,".game-version")?;
    if marker.exists() && fs::read_to_string(&marker)?.trim()!=job.version.id { return Err("Version folder collision".into()) }
    let incomplete=safe(&dest,".install-incomplete")?;
    let receipt=safe(&dest,".native-installed")?;
    let provenance=safe(&dest,".native-source.json")?;
    let mut names=vec![]; files(&package,&package,&mut names)?;
    let mut sizes=0u64;
    for name in &names { safe(&dest,name)?; sizes+=package.join(name).metadata()?.len(); }
    if fs2::available_space(&dest)?<sizes+64*1024*1024 { return Err("Insufficient space to install".into()) }
    status("Instalowanie zweryfikowanych plików…");
    fs::write(&incomplete, &job.version.id)?; fs::write(marker,&job.version.id)?;
    for name in names {
        let src=package.join(&name); let dst=safe(&dest,&name)?;
        let seed=["resourcepacks/","mods/","inactive-shaderpacks/"].iter().any(|p| name.starts_with(p));
        if dst.exists() && (seed || hash(&src)?==hash(&dst)?) { continue }
        fs::create_dir_all(dst.parent().unwrap())?;
        // Failed/interrupted commit keeps the incomplete marker, disabling Play.
        fs::copy(&src,&dst)?;
        if hash(&src)?!=hash(&dst)? { return Err("Installed file verification failed".into()) }
    }
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; for name in [exe("palmbeachcraft"),exe("pbc-server")] { fs::set_permissions(dest.join(name),fs::Permissions::from_mode(0o755))?; } }
    fs::write(provenance,serde_json::to_vec_pretty(&serde_json::json!({"resourceCommit":commit,"cloud":job.cloud,"version":job.version.id}))?)?;
    fs::write(receipt,&job.version.id)?; fs::remove_file(incomplete)?;
    Ok(())
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn ids_and_paths() {
        assert_eq!(folder("0.1.0").unwrap(),"010"); assert_eq!(folder("latest").unwrap(),"latest");
        for id in ["","../main","1..0","main"] { assert!(folder(id).is_err()); }
        for p in ["../x","assets/../x","a\\b","/tmp/x","C:/x","CON.txt","a/","x:ads"] { assert!(safe(Path::new("test-root"),p).is_err(),"{p}"); }
        assert!(safe(Path::new("test-root"),"assets/żółw.png").is_ok());
    }
    #[test] fn bundled_catalog() { let c:Catalog=serde_json::from_str(include_str!("../versions.json")).unwrap(); assert_eq!(c.versions.len(),2); }
}

#[cfg(test)]
mod archive_tests {
    use super::*;
    use std::io::Write;
    fn fixture(name: &str) -> (Scratch, PathBuf, PathBuf) {
        let root=Scratch(std::env::temp_dir().join(format!("pbc-zip-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
        fs::create_dir_all(&root.0).unwrap();
        let archive=root.0.join("test.zip");
        let mut writer=zip::ZipWriter::new(File::create(&archive).unwrap());
        writer.start_file(name,zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(b"fixture").unwrap(); writer.finish().unwrap();
        let out=root.0.join("out"); fs::create_dir(&out).unwrap();
        (root,archive,out)
    }
    #[test] fn extracts_selected_resources() {
        let (_root,archive,out)=fixture("repo-sha/assets/shaders/test.wesl");
        extract(&archive,&out,true).unwrap();
        assert_eq!(fs::read(out.join("assets/shaders/test.wesl")).unwrap(),b"fixture");
    }
    #[test] fn rejects_archive_traversal() {
        let (root,archive,out)=fixture("repo-sha/assets/../../escaped");
        assert!(extract(&archive,&out,true).is_err());
        assert!(!root.0.join("escaped").exists());
    }
    #[test] fn does_not_extract_repository_code() {
        let (_root,archive,out)=fixture("repo-sha/src/main.rs");
        extract(&archive,&out,true).unwrap();
        assert!(!out.join("src").exists());
    }
    #[cfg(unix)]
    #[test] fn rejects_local_symlinks() {
        let (root,_archive,out)=fixture("ignored");
        let source=root.0.join("link");
        std::os::unix::fs::symlink(&out,&source).unwrap();
        assert!(copy_tree(&source,&root.0.join("copy")).is_err());
    }
}
