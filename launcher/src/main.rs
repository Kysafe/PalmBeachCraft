#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod backend;
mod bootstrap;
use backend::{Event, Install};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, fs, io::{BufRead, BufReader}, path::PathBuf, process::{Command, Stdio}, sync::mpsc::{self, Receiver, SyncSender}, time::Duration};

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings { version: usize, cloud: bool, local_exes: bool, binaries: String, resources: String, username: String, profile: bool }
impl Default for Settings {
    fn default() -> Self {
        let checkout=PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        let (repo,binaries)=if checkout.join("Cargo.toml").is_file() && checkout.join("assets").is_dir() {
            (checkout.clone(),checkout.join("target/release"))
        } else {
            let dir=std::env::current_exe().ok().and_then(|p|p.parent().map(|p|p.to_path_buf())).unwrap_or_else(||PathBuf::from("."));
            (dir.clone(),dir)
        };
        Self { version:0, cloud:false, local_exes:true, binaries:binaries.display().to_string(), resources:repo.display().to_string(), username:"Player".into(), profile:false }
    }
}
fn valid_name(name: &str) -> bool { (3..=16).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b==b'_') }
fn config_path() -> PathBuf { backend::root().join("Launcher/native-settings.json") }
struct Launcher {
    settings: Settings, catalog: Vec<backend::Version>, status: String,
    tx: SyncSender<Event>, rx: Receiver<Event>, busy: bool, running: bool,
    logs: VecDeque<String>, show_logs: bool, logo: egui::TextureHandle,
}
impl Launcher {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals=egui::Visuals::dark();
        visuals.panel_fill=Color32::from_rgb(29,27,23);
        visuals.window_fill=Color32::from_rgb(38,34,28);
        visuals.selection.bg_fill=Color32::from_rgb(91,116,57);
        visuals.widgets.inactive.bg_fill=Color32::from_rgb(67,59,46);
        visuals.widgets.hovered.bg_fill=Color32::from_rgb(101,118,69);
        visuals.widgets.active.bg_fill=Color32::from_rgb(128,146,84);
        // Square, block-like controls rather than rounded launcher cards.
        visuals.widgets.inactive.corner_radius=egui::CornerRadius::ZERO;
        visuals.widgets.hovered.corner_radius=egui::CornerRadius::ZERO;
        visuals.widgets.active.corner_radius=egui::CornerRadius::ZERO;
        cc.egui_ctx.set_visuals(visuals);
        let mut fonts=egui::FontDefinitions::default();
        fonts.font_data.insert("voxel".into(),egui::FontData::from_static(include_bytes!("../../assets/fonts/VT323-Regular.ttf")).into());
        fonts.families.entry(egui::FontFamily::Name("voxel".into())).or_default().push("voxel".into());
        cc.egui_ctx.set_fonts(fonts);
        let img=image::load_from_memory(include_bytes!("../../assets/textures/Logo/mainscreen.webp")).expect("Bundled logo").to_rgba8();
        let logo=cc.egui_ctx.load_texture("game-logo",egui::ColorImage::from_rgba_unmultiplied([img.width() as usize,img.height() as usize],img.as_raw()),egui::TextureOptions::LINEAR);
        let settings=fs::read(config_path()).ok().and_then(|d|serde_json::from_slice(&d).ok()).unwrap_or_default();
        let (catalog,status)=match backend::catalog() { Ok(c)=>(c.versions,"Gotowy. Wybierz źródło instalacji.".into()), Err(e)=>(vec![],format!("Błąd katalogu: {e}")) };
        let (tx,rx)=mpsc::sync_channel(512);
        Self {settings,catalog,status,tx,rx,busy:false,running:false,logs:VecDeque::new(),show_logs:false,logo}
    }
    fn save(&mut self) -> bool {
        let p=config_path();
        let result=(|| -> Result<(),Box<dyn std::error::Error>> { fs::create_dir_all(p.parent().unwrap())?; fs::write(p,serde_json::to_vec_pretty(&self.settings)?)?; Ok(()) })();
        if let Err(e)=result { self.status=format!("Nie zapisano ustawień: {e}"); false } else { true }
    }
    fn install(&mut self) {
        if !self.save() { return }
        let job=Install { version:self.catalog[self.settings.version].clone(), cloud:self.settings.cloud, local_exes:self.settings.local_exes, binaries:PathBuf::from(&self.settings.binaries), resources:PathBuf::from(&self.settings.resources) };
        self.busy=true; self.status="Przygotowywanie instalacji…".into();
        let tx=self.tx.clone();
        std::thread::spawn(move || {
            let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||backend::install(job,&tx)))
                .map_err(|_|"Installer worker panicked".to_owned()).and_then(|r|r.map_err(|e|e.to_string()));
            let _=tx.send(Event::Installed(result));
        });
    }
    fn play(&mut self) {
        if !valid_name(&self.settings.username) { self.status="Nazwa: 3–16 znaków, litery A–Z, cyfry i _.".into(); return }
        if !self.save() { return }
        let v=&self.catalog[self.settings.version];
        let result=(|| -> Result<_,Box<dyn std::error::Error+Send+Sync>> {
            let lock=backend::lock(&v.id)?;
            if !backend::ready(v) { return Err("Instalacja niekompletna — zainstaluj lub napraw.".into()) }
            let dir=backend::target(&v.id)?;
            let mut cmd=Command::new(dir.join(backend::exe("palmbeachcraft")));
            cmd.current_dir(&dir).env("PBC_DATA_DIR",&dir).env("PBC_PLAYER_NAME",&self.settings.username)
                .env_remove("PBC_CPU_PROFILE").stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
            if self.settings.profile { cmd.arg("--profile-cpu"); }
            #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x08000000); }
            Ok((cmd.spawn()?,lock))
        })();
        match result {
            Err(e)=>self.status=e.to_string(),
            Ok((mut child,lock))=>{
                self.running=true; self.logs.clear(); self.status="Gra uruchomiona. Logi są dostępne pod przyciskiem.".into();
                let tx=self.tx.clone(); pipe(child.stdout.take().unwrap(),"OUT",tx.clone());
                pipe(child.stderr.take().unwrap(),"ERR",tx.clone());
                std::thread::spawn(move || { let result=child.wait().map(|s|s.to_string()).unwrap_or_else(|e|e.to_string()); drop(lock); let _=tx.send(Event::Exited(result)); });
            }
        }
    }
}
fn pipe(reader: impl std::io::Read+Send+'static, label: &'static str, tx:SyncSender<Event>) {
    std::thread::spawn(move || {
        // Cap individual lines as well as retained history. Drain even if UI closed.
        let mut reader=BufReader::new(reader); let mut line=Vec::new();
        loop {
            let available=match reader.fill_buf() { Ok(b) if !b.is_empty()=>b, _=>break };
            let end=available.iter().position(|b|*b==b'\n').map(|n|n+1).unwrap_or(available.len());
            let complete=available[end-1]==b'\n';
            let keep=end.min(8192usize.saturating_sub(line.len())); line.extend_from_slice(&available[..keep]); reader.consume(end);
            if complete { let _=tx.send(Event::Log(format!("[{label}] {}",String::from_utf8_lossy(&line).trim_end()))); line.clear(); }
        }
        if !line.is_empty() { let _=tx.send(Event::Log(format!("[{label}] {}",String::from_utf8_lossy(&line)))); }
    });
}
impl eframe::App for Launcher {
    fn update(&mut self,ctx:&egui::Context,_frame:&mut eframe::Frame) {
        for _ in 0..512 {
            let Ok(event)=self.rx.try_recv() else {break};
            match event {
                Event::Status(s)=>self.status=s,
                Event::Installed(r)=>{ self.busy=false; self.status=match r {Ok(())=>"Zainstalowano. Możesz grać offline.".into(),Err(e)=>format!("Instalacja nieudana: {e}")}; },
                Event::Log(s)=>{if self.logs.len()>=3000 { self.logs.pop_front(); } self.logs.push_back(s);},
                Event::Exited(s)=>{self.running=false; self.status=format!("Gra zakończona: {s}");}
            }
        }
        // Also drain final stdout/stderr arriving just after the exit event.
        ctx.request_repaint_after(Duration::from_millis(if self.busy || self.running {100} else {250}));
        if ctx.input(|i|i.viewport().close_requested()) {
            if self.busy || self.running {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.status="Poczekaj na instalację lub zamknij grę przed zamknięciem launchera (odbiera jej logi).".into();
            } else { self.save(); }
        }
        egui::CentralPanel::default().show(ctx,|ui| {
            ui.add_space(14.);
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(ui.available_width().min(680.),120.)));
                ui.label(RichText::new("TWÓJ ŚWIAT • TWOJE ZASADY").font(egui::FontId::new(23.,egui::FontFamily::Name("voxel".into()))).color(Color32::from_rgb(226,134,175)));
            });
            ui.add_space(18.);
            if self.catalog.is_empty() { ui.colored_label(Color32::LIGHT_RED,&self.status); return }
            self.settings.version=self.settings.version.min(self.catalog.len()-1);
            ui.add_enabled_ui(!self.busy && !self.running,|ui| {
                egui::Grid::new("settings").num_columns(2).spacing([24.,14.]).show(ui,|ui| {
                    ui.label("WERSJA");
                    egui::ComboBox::from_id_salt("version").selected_text(&self.catalog[self.settings.version].label).show_ui(ui,|ui| {
                        for (i,v) in self.catalog.iter().enumerate() {ui.selectable_value(&mut self.settings.version,i,&v.label);}
                    }); ui.end_row();
                    ui.label("NAZWA GRACZA"); ui.add(egui::TextEdit::singleline(&mut self.settings.username).char_limit(16)); ui.end_row();
                    ui.label("INSTALACJA"); ui.horizontal(|ui|{ui.selectable_value(&mut self.settings.cloud,false,"▣ Local");ui.selectable_value(&mut self.settings.cloud,true,"☁ Cloud");}); ui.end_row();
                });
                ui.add_space(12.);
                if self.settings.cloud {
                    let s=&self.catalog[self.settings.version].source;
                    ui.label(format!("Zasoby: {} / {}",s.repository,s.branch));
                    ui.checkbox(&mut self.settings.local_exes,"Użyj lokalnych plików wykonywalnych (tryb testowy)");
                    if !self.settings.local_exes { ui.label("Binaria: ZIP HTTPS z katalogu wersji. Google Drive wymaga bezpośredniego pobierania i SHA256."); }
                } else {
                    ui.label("Folder zasobów (projekt lub paczka zawierająca assets/):");
                    ui.add(egui::TextEdit::singleline(&mut self.settings.resources).desired_width(f32::INFINITY));
                }
                if !self.settings.cloud || self.settings.local_exes {
                    ui.label("Folder binariów (np. target/release; wymagane gra i serwer):");
                    ui.add(egui::TextEdit::singleline(&mut self.settings.binaries).desired_width(f32::INFINITY));
                }
                ui.add_space(12.); ui.checkbox(&mut self.settings.profile,"Profilowanie CPU — --profile-cpu");
                ui.label(RichText::new("Nazwa lokalna: 3–16 znaków A–Z, 0–9, _. Nie jest kontem ani uwierzytelnieniem.").small());
                ui.add_space(14.);
                ui.horizontal(|ui| {
                    let ready=backend::ready(&self.catalog[self.settings.version]);
                    if ui.add_enabled(ready && valid_name(&self.settings.username),egui::Button::new(RichText::new("GRAJ").font(egui::FontId::new(32.,egui::FontFamily::Name("voxel".into())))).fill(Color32::from_rgb(84,112,52)).min_size(egui::vec2(210.,52.))).clicked() {self.play();}
                    if ui.add_sized([210.,52.],egui::Button::new(if ready {"Aktualizuj / napraw"} else {"Zainstaluj"})).clicked() {self.install();}
                });
            });
            ui.add_space(12.);
            if ui.button(if self.show_logs {"Ukryj logi gry"} else {"Pokaż logi gry"}).clicked() {self.show_logs=!self.show_logs;}
            if self.busy {ui.spinner();}
            ui.label(&self.status);
            if let Ok(p)=backend::target(&self.catalog[self.settings.version].id) { ui.label(RichText::new(format!("Instalacja: {}",p.display())).small().weak()); }
        });
        egui::Window::new("Logi gry • stdout / stderr").open(&mut self.show_logs).default_size([780.,400.]).show(ctx,|ui| {
            ui.horizontal(|ui| {
                if ui.button("Kopiuj").clicked() { ui.ctx().copy_text(self.logs.iter().cloned().collect::<Vec<_>>().join("\n")); }
                if ui.button("Wyczyść widok").clicked() {self.logs.clear();}
                ui.label("Ostatnie 3000 linii; maks. 8 KiB na linię.");
            });
            egui::ScrollArea::vertical().stick_to_bottom(true).show(ui,|ui|{for line in &self.logs {ui.monospace(line);}});
        });
    }
}
fn main() -> eframe::Result {
    let bootstrap_error=match bootstrap::install_and_relaunch() {
        Ok(true)=>return Ok(()),
        Ok(false)=>None,
        Err(error)=>Some(error),
    };
    let image=image::load_from_memory(include_bytes!("../../assets/branding/Icon.jpg")).expect("Bundled icon").to_rgba8();
    let icon=egui::IconData {width:image.width(),height:image.height(),rgba:image.into_raw()};
    let options=eframe::NativeOptions { viewport:egui::ViewportBuilder::default().with_title("PalmBeachCraft Launcher").with_inner_size([860.,760.]).with_min_inner_size([700.,700.]).with_icon(icon), ..Default::default() };
    eframe::run_native("PalmBeachCraft Launcher",options,Box::new(move |cc| {
        let mut app=Launcher::new(cc);
        if let Some(error)=bootstrap_error {app.status=error;}
        Ok(Box::new(app))
    }))
}
#[cfg(test)] mod tests { use super::*; #[test] fn usernames() {assert!(valid_name("Player_01"));for n in ["ab","a b","ąbc","aaaaaaaaaaaaaaaaa"] {assert!(!valid_name(n));}} }
