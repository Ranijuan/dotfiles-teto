use eframe::egui;
use std::{
    path::PathBuf,
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use teto_suite::*;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Musica,
    Descargar,
    Biblioteca,
}

struct Player {
    tab: Tab,
    songs: Vec<PathBuf>,
    filter: String,
    shuffle: bool,
    volume: f32,
    child: Option<Child>,
    now: Arc<Mutex<String>>,
    query: String,
    status: Arc<Mutex<String>>,
    results: Arc<Mutex<Vec<(String, String)>>>,
    log: Arc<Mutex<Vec<String>>>,
    dl_done: Arc<AtomicBool>,
    confirm: Option<PathBuf>,
    gfilter: String,
    progress: Arc<Mutex<(u32, u32)>>,
}

fn parse_progress(line: &str) -> Option<(u32, u32)> {
    let t = line.trim().strip_suffix("complete")?.trim();
    let (a, b) = t.split_once('/')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn ctl(args: &[&str]) {
    let mut c = Command::new("playerctl");
    c.args(["-p", "mpv"]).args(args);
    spawn_detached(c);
}

impl Player {
    fn new() -> Self {
        let now = Arc::new(Mutex::new(String::new()));
        let n = now.clone();
        thread::spawn(move || {
            loop {
                let out = Command::new("playerctl")
                    .args(["-p", "mpv", "metadata", "--format", "{{artist}} - {{title}}"])
                    .output();
                let txt = match out {
                    Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
                    _ => String::new(),
                };
                *n.lock().unwrap() = txt;
                thread::sleep(Duration::from_secs(2));
            }
        });
        Self {
            tab: Tab::Musica,
            songs: list_songs(),
            filter: String::new(),
            shuffle: false,
            volume: 0.7,
            child: None,
            now,
            query: String::new(),
            status: Arc::new(Mutex::new(String::new())),
            results: Arc::new(Mutex::new(vec![])),
            log: Arc::new(Mutex::new(vec![])),
            dl_done: Arc::new(AtomicBool::new(false)),
            confirm: None,
            gfilter: String::new(),
            progress: Arc::new(Mutex::new((0, 0))),
        }
    }

    fn play_from(&mut self, idx: usize) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let mut list = self.songs.clone();
        let mut start = 0;
        if self.shuffle {
            let chosen = list.remove(idx);
            shuffle_by_time(&mut list);
            list.insert(0, chosen);
        } else {
            start = idx;
        }
        let mut c = Command::new("mpv");
        c.args(["--no-video", "--no-terminal", "--script-opts=player=1"])
            .arg(format!("--volume={}", (self.volume * 100.0) as i32))
            .arg(format!("--playlist-start={start}"));
        self.child = c.args(&list).spawn().ok();
    }

    fn start_search(&self, q: String) {
        if q.is_empty() {
            return;
        }
        let results = self.results.clone();
        let status = self.status.clone();
        *status.lock().unwrap() = "Buscando...".into();
        thread::spawn(move || match yt_search(&q) {
            Some(list) => {
                *results.lock().unwrap() = list;
                *status.lock().unwrap() = "Elige una canción para descargar.".into();
            }
            None => *status.lock().unwrap() = "Error al buscar (¿internet / yt-dlp?).".into(),
        });
    }

    fn start_download(&self, target: String) {
        let status = self.status.clone();
        let log = self.log.clone();
        let done = self.dl_done.clone();
        let progress = self.progress.clone();
        *progress.lock().unwrap() = (0, 0);
        *status.lock().unwrap() = "Descargando...".into();
        log.lock().unwrap().clear();
        thread::spawn(move || {
            let ok = download_any(&target, |line| {
                if let Some(p) = parse_progress(&line) {
                    *progress.lock().unwrap() = p;
                }
                let mut l = log.lock().unwrap();
                l.push(line);
                if l.len() > 30 {
                    l.remove(0);
                }
            });
            *status.lock().unwrap() = if ok {
                "Listo. Mira la terminal de abajo.".to_string()
            } else {
                "Error al descargar (revisa yt-dlp y ffmpeg).".to_string()
            };
            done.store(true, Ordering::Relaxed);
        });
    }

    fn ui_music(&mut self, ui: &mut egui::Ui) {
        let now = self.now.lock().unwrap().clone();
        let now = now.trim_start_matches(" - ").to_string();
        ui.label(if now.is_empty() { "Nada sonando".to_string() } else { now });
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button("Anterior").clicked() { ctl(&["previous"]); }
            if ui.button("Play/Pausa").clicked() { ctl(&["play-pause"]); }
            if ui.button("Siguiente").clicked() { ctl(&["next"]); }
            if ui.button("Detener").clicked() { ctl(&["stop"]); }
        });
        ui.checkbox(&mut self.shuffle, "Aleatorio (aplica al elegir una canción)");
        if ui.add(egui::Slider::new(&mut self.volume, 0.0..=1.0).text("Volumen")).changed() {
            let v = format!("{:.2}", self.volume);
            ctl(&["volume", v.as_str()]);
        }
        ui.separator();

        ui.horizontal(|ui| {
            ui.label("Buscar:");
            ui.text_edit_singleline(&mut self.filter);
            if ui.button("Actualizar").clicked() {
                self.songs = list_songs();
            }
        });

        let f = self.filter.to_lowercase();
        let mut to_play: Option<usize> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, p) in self.songs.iter().enumerate() {
                let name = song_name(p);
                if !f.is_empty() && !name.to_lowercase().contains(&f) {
                    continue;
                }
                if ui.button(name).clicked() {
                    to_play = Some(i);
                }
            }
        });
        if let Some(i) = to_play {
            self.play_from(i);
        }
    }

    fn ui_gallery(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Actualizar").clicked() {
                self.songs = list_songs();
            }
            if ui.button("Abrir carpeta").clicked() {
                let mut c = Command::new("xdg-open");
                c.arg(music_dir());
                spawn_detached(c);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Buscar:");
            ui.text_edit_singleline(&mut self.gfilter);
        });
        let f = self.gfilter.to_lowercase();
        let shown = self
            .songs
            .iter()
            .filter(|p| f.is_empty() || song_name(p).to_lowercase().contains(&f))
            .count();
        if f.is_empty() {
            ui.label(format!("{} canciones descargadas", self.songs.len()));
        } else {
            ui.label(format!("{} de {} canciones", shown, self.songs.len()));
        }
        ui.separator();

        let mut ask: Option<PathBuf> = None;
        let mut del: Option<PathBuf> = None;
        let mut cancel = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for p in &self.songs {
                let name = song_name(p);
                if !f.is_empty() && !name.to_lowercase().contains(&f) {
                    continue;
                }
                ui.horizontal(|ui| {
                    if self.confirm.as_ref() == Some(p) {
                        ui.label(format!("¿Borrar \"{}\"?", song_name(p)));
                        if ui.button("Sí").clicked() {
                            del = Some(p.clone());
                        }
                        if ui.button("No").clicked() {
                            cancel = true;
                        }
                    } else {
                        if ui.button("Borrar").clicked() {
                            ask = Some(p.clone());
                        }
                        ui.label(song_name(p));
                    }
                });
            }
        });
        if let Some(p) = ask {
            self.confirm = Some(p);
        }
        if cancel {
            self.confirm = None;
        }
        if let Some(p) = del {
            let _ = std::fs::remove_file(&p);
            self.confirm = None;
            self.songs = list_songs();
        }
    }

    fn ui_download(&mut self, ui: &mut egui::Ui) {
        let (d, t) = *self.progress.lock().unwrap();
        if t > 0 {
            let frac = d as f32 / t as f32;
            ui.add(egui::ProgressBar::new(frac).text(format!("{d}/{t}  ({}%)", (frac * 100.0) as u32)));
            ui.separator();
        }
        ui.label("Buscar en internet (nombre o URL):");
        ui.text_edit_singleline(&mut self.query);
        if ui.button("Buscar").clicked() {
            let q = self.query.trim().to_string();
            if q.starts_with("http") {
                self.start_download(q);
            } else {
                self.start_search(q);
            }
        }
        ui.label(self.status.lock().unwrap().clone());

        let res = self.results.lock().unwrap().clone();
        let mut to_dl: Option<String> = None;
        if !res.is_empty() {
            ui.label("Resultados (clic para descargar):");
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for (t, id) in &res {
                    if ui.button(t).clicked() {
                        to_dl = Some(id.clone());
                    }
                }
            });
        }
        if let Some(id) = to_dl {
            self.start_download(format!("https://www.youtube.com/watch?v={id}"));
        }
        egui::CollapsingHeader::new("Terminal").default_open(true).show(ui, |ui| {
            for l in self.log.lock().unwrap().iter().rev().take(8).rev() {
                ui.monospace(l);
            }
        });
    }
}

impl eframe::App for Player {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        let wait = if self.tab == Tab::Descargar { 500 } else { 2000 };
        ctx.request_repaint_after(Duration::from_millis(wait));
        if self.dl_done.swap(false, Ordering::Relaxed) {
            self.songs = list_songs();
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("TETO PLAYER");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Musica, "Música");
                ui.selectable_value(&mut self.tab, Tab::Descargar, "Descargar");
                ui.selectable_value(&mut self.tab, Tab::Biblioteca, "Biblioteca");
            });
            ui.separator();
            match self.tab {
                Tab::Musica => self.ui_music(ui),
                Tab::Descargar => self.ui_download(ui),
                Tab::Biblioteca => self.ui_gallery(ui),
            }
        });
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([420.0, 640.0]).with_app_id("teto-player"),
        ..Default::default()
    };
    eframe::run_native("TETO PLAYER", options, Box::new(|_cc| Ok(Box::new(Player::new()))))
}