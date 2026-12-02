use chrono::{Datelike, Local, Timelike};
use eframe::egui;
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use teto_suite::*;

fn stop_alarm_sound() {
    let _ = Command::new("pkill").args(["-f", "script-opts=alarma=1"]).status();
}

// ---------- demonio (siempre activo, sin ventana) ----------
fn ring(song: &str, label: &str) {
    let mut files = list_songs();
    if !song.is_empty() {
        let one: Vec<PathBuf> = files.iter().filter(|p| file_name(p) == song).cloned().collect();
        if !one.is_empty() {
            files = one;
        }
    }
    if !files.is_empty() {
        let mut c = Command::new("mpv");
        c.args(["--no-video", "--no-terminal", "--volume=70", "--shuffle", "--loop-playlist=inf", "--script-opts=alarma=1"])
            .args(files);
        spawn_detached(c);
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut g = Command::new(exe);
        g.args(["--ringing", label, song])
            .env("WAYLAND_DISPLAY", std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-1".into()));
        spawn_detached(g);
    }
}

fn daemon() {
    let mut fired: HashSet<String> = HashSet::new();
    loop {
        let now = Local::now();
        let wd = now.weekday().num_days_from_monday();
        let date = now.format("%Y%m%d%H%M").to_string();
        for a in load_alarms() {
            if a.enabled && a.hour == now.hour() && a.min == now.minute() && (a.days as u32) & (1u32 << wd) != 0 {
                let key = format!("{date}{}{}", a.song, a.label);
                if fired.insert(key) {
                    ring(&a.song, &a.label);
                }
            }
        }
        if fired.len() > 100 {
            fired.clear();
        }

        let sn = conf_dir().join("snooze");
        if let Ok(s) = fs::read_to_string(&sn) {
            let p: Vec<&str> = s.trim_end().splitn(3, '\t').collect();
            if let Some(t) = p.first().and_then(|x| x.parse::<u64>().ok()) {
                if now_secs() >= t {
                    let _ = fs::remove_file(&sn);
                    ring(p.get(1).copied().unwrap_or(""), p.get(2).copied().unwrap_or(""));
                }
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

// ---------- ventana "sonando" ----------
struct Ringing {
    label: String,
    song: String,
}

impl eframe::App for Ringing {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading(format!("¡{}!", self.label));
            ui.label(Local::now().format("%H:%M:%S").to_string());
            ui.add_space(10.0);
            let size = egui::vec2(ui.available_width(), 40.0);
            if ui.add_sized(size, egui::Button::new("Pausar / Reanudar")).clicked() {
                let mut c = Command::new("playerctl");
                c.args(["-p", "mpv", "play-pause"]);
                spawn_detached(c);
            }
            if ui.add_sized(size, egui::Button::new("Posponer 5 min")).clicked() {
                stop_alarm_sound();
                let _ = fs::create_dir_all(conf_dir());
                let _ = fs::write(conf_dir().join("snooze"), format!("{}\t{}\t{}", now_secs() + 300, self.song, self.label));
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if ui.add_sized(size, egui::Button::new("Cancelar alarma")).clicked() {
                stop_alarm_sound();
                let _ = fs::remove_file(conf_dir().join("snooze"));
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

// ---------- ventana principal (3 secciones) ----------
#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Alarmas,
    Galeria,
}

#[allow(dead_code)]
struct App {
    tab: Tab,
    alarms: Vec<Alarm>,
    songs: Vec<PathBuf>,
    query: String,
    status: Arc<Mutex<String>>,
    results: Arc<Mutex<Vec<(String, String)>>>,
    log: Arc<Mutex<Vec<String>>>,
    dl_done: Arc<AtomicBool>,
    confirm: Option<PathBuf>,
}

#[allow(dead_code)]
impl App {
    fn new() -> Self {
        Self {
            tab: Tab::Alarmas,
            alarms: load_alarms(),
            songs: list_songs(),
            query: String::new(),
            status: Arc::new(Mutex::new(String::new())),
            results: Arc::new(Mutex::new(vec![])),
            log: Arc::new(Mutex::new(vec![])),
            dl_done: Arc::new(AtomicBool::new(false)),
            confirm: None,
        }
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
        *status.lock().unwrap() = "Descargando...".into();
        log.lock().unwrap().clear();
        thread::spawn(move || {
            let ok = yt_download(&target, |line| {
                let mut l = log.lock().unwrap();
                l.push(line);
                if l.len() > 30 {
                    l.remove(0);
                }
            });
            *status.lock().unwrap() = if ok {
                "Descargada. Ya está en la Galería.".to_string()
            } else {
                "Error al descargar (revisa yt-dlp y ffmpeg).".to_string()
            };
            done.store(true, Ordering::Relaxed);
        });
    }

    fn ui_alarms(&mut self, ui: &mut egui::Ui) {
        let before = self.alarms.clone();
        let names: Vec<String> = self.songs.iter().map(|p| file_name(p)).collect();
        let mut del: Option<usize> = None;

        ui.label(format!("Hora actual: {}", Local::now().format("%H:%M:%S")));
        ui.small("Suenan aunque cierres esta ventana (servicio en segundo plano).");
        if ui.button("+ Nueva alarma").clicked() {
            self.alarms.push(Alarm::new());
        }
        ui.separator();

        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, a) in self.alarms.iter_mut().enumerate() {
                ui.group(|ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut a.enabled, "");
                        ui.add(egui::DragValue::new(&mut a.hour).range(0..=23));
                        ui.label(":");
                        ui.add(egui::DragValue::new(&mut a.min).range(0..=59));
                        ui.add(egui::TextEdit::singleline(&mut a.label).desired_width(120.0));
                        if ui.button("Borrar").clicked() {
                            del = Some(i);
                        }
                    });
                    ui.horizontal(|ui| {
                        for (d, n) in ["L", "M", "X", "J", "V", "S", "D"].iter().enumerate() {
                            let mut on = a.days & (1u8 << d) != 0;
                            if ui.toggle_value(&mut on, *n).changed() {
                                a.days ^= 1u8 << d;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Canción:");
                        let current = if a.song.is_empty() { "Todas (aleatorio)".to_string() } else { a.song.clone() };
                        egui::ComboBox::new(("song", i), "").selected_text(current).show_ui(ui, |ui| {
                            ui.selectable_value(&mut a.song, String::new(), "Todas (aleatorio)");
                            for n in &names {
                                ui.selectable_value(&mut a.song, n.clone(), n);
                            }
                        });
                    });
                });
            }
        });

        if let Some(i) = del {
            self.alarms.remove(i);
        }
        if before != self.alarms {
            save_alarms(&self.alarms);
        }
    }

    fn ui_download(&mut self, ui: &mut egui::Ui) {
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
        ui.label(format!("{} canciones", self.songs.len()));
        ui.separator();

        let mut ask: Option<PathBuf> = None;
        let mut del: Option<PathBuf> = None;
        let mut cancel = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for p in &self.songs {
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
            let _ = fs::remove_file(&p);
            self.confirm = None;
            self.songs = list_songs();
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_secs(1));
        if self.dl_done.swap(false, Ordering::Relaxed) {
            self.songs = list_songs();
        }
        egui::TopBottomPanel::top("tabs").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("ALARMA TETO");
                ui.separator();
                ui.selectable_value(&mut self.tab, Tab::Alarmas, "Alarmas");
                ui.selectable_value(&mut self.tab, Tab::Galeria, "Galería");
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Alarmas => self.ui_alarms(ui),
            Tab::Galeria => self.ui_gallery(ui),
        });
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("");
    if mode == "--daemon" {
        daemon();
        return Ok(());
    }
    let ringing = mode == "--ringing";
    let label = args.get(2).cloned().unwrap_or_else(|| "Alarma".into());
    let song = args.get(3).cloned().unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(if ringing { [320.0, 220.0] } else { [480.0, 620.0] })
            .with_app_id(if ringing { "alarma-teto-ring" } else { "alarma-teto" }),
        ..Default::default()
    };
    eframe::run_native(
        "ALARMA-TETO",
        options,
        Box::new(move |_cc| {
            Ok(if ringing {
                Box::new(Ringing { label, song }) as Box<dyn eframe::App>
            } else {
                Box::new(App::new())
            })
        }),
    )
}
