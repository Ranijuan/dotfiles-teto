use eframe::egui;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use teto_suite::*;

#[derive(PartialEq, Clone)]
enum View {
    Musica,
    Biblioteca,
    Letras,
    Playlist(String),
}

// ---------- colores (sacados de la captura) ----------
fn theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    let bg = egui::Color32::from_rgb(28, 20, 22);
    let panel = egui::Color32::from_rgb(36, 26, 28);
    let card = egui::Color32::from_rgb(56, 38, 38);
    let hover = egui::Color32::from_rgb(82, 54, 54);
    let accent = egui::Color32::from_rgb(244, 166, 160);
    v.panel_fill = panel;
    v.window_fill = bg;
    v.extreme_bg_color = bg;
    v.faint_bg_color = card;
    v.selection.bg_fill = accent;
    v.selection.stroke.color = egui::Color32::BLACK;
    v.hyperlink_color = accent;
    v.widgets.inactive.bg_fill = card;
    v.widgets.inactive.weak_bg_fill = card;
    v.widgets.hovered.bg_fill = hover;
    v.widgets.hovered.weak_bg_fill = hover;
    v.widgets.active.bg_fill = accent;
    v.widgets.active.weak_bg_fill = accent;
    let r = egui::Rounding::same(10.0);
    v.widgets.noninteractive.rounding = r;
    v.widgets.inactive.rounding = r;
    v.widgets.hovered.rounding = r;
    v.widgets.active.rounding = r;
    ctx.set_visuals(v);
}

fn parse_progress(line: &str) -> Option<(u32, u32)> {
    let t = line.trim().strip_suffix("complete")?.trim();
    let (a, b) = t.split_once('/')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn url_encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn tags(path: &Path) -> (String, String) {
    let out = Command::new("ffprobe").args(["-v", "error", "-show_entries", "format_tags=artist,album", "-of", "default=noprint_wrappers=1"]).arg(path).output();
    let mut artist = String::new();
    let mut album = String::new();
    if let Ok(out) = out {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(v) = line.strip_prefix("TAG:artist=") { artist = v.trim().to_string(); }
            if let Some(v) = line.strip_prefix("TAG:album=") { album = v.trim().to_string(); }
        }
    }
    if artist.is_empty() { artist = fallback_tags(path).0; }
    if album.is_empty() { album = "Sencillos".into(); }
    (artist, album)
}

fn fallback_tags(path: &Path) -> (String, String) {
    let artist = song_name(path).split_once(" - ").map(|(a, _)| a.to_string()).unwrap_or_else(|| "Artista desconocido".into());
    (artist, "Sencillos".into())
}

fn ctl(args: &[&str]) {
    let mut c = Command::new("playerctl");
    c.args(["-p", "mpv"]).args(args);
    spawn_detached(c);
}

// abre la ventana de descargas (este mismo programa con --descargas)
fn open_downloads() {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("teto-player"));
    let mut c = Command::new(exe);
    c.arg("--descargas");
    spawn_detached(c);
}

// menú "+ Playlist": devuelve el nombre de la playlist elegida
fn add_menu(ui: &mut egui::Ui, pls: &[String]) -> Option<String> {
    let mut chosen = None;
    ui.menu_button("+ Playlist", |ui| {
        if pls.is_empty() {
            ui.label("Crea una playlist primero");
        }
        for n in pls {
            if ui.button(n).clicked() {
                chosen = Some(n.clone());
                ui.close_menu();
            }
        }
    });
    chosen
}

// =====================================================
//  PLAYER
// =====================================================
struct Player {
    view: View,
    songs: Vec<PathBuf>,
    filter: String,
    shuffle: bool,
    volume: f32,
    child: Option<Child>,
    now: Arc<Mutex<String>>,
    confirm: Option<PathBuf>,
    gfilter: String,
    metadata: Arc<Mutex<HashMap<PathBuf, (String, String)>>>,
    metadata_scanning: Arc<AtomicBool>,
    playlists: Vec<String>,
    new_name: Option<String>,
    confirm_pl: bool,
    last_scan: Instant,
    duplicate_groups: Vec<Vec<PathBuf>>,
    pending_delete: Option<Vec<PathBuf>>,
    covers: HashMap<PathBuf, egui::TextureHandle>,
    cover_order: VecDeque<PathBuf>,
    covers_missing: HashSet<PathBuf>,
    lyrics: Arc<Mutex<String>>,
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
            view: View::Musica,
            songs: list_songs(),
            filter: String::new(),
            shuffle: false,
            volume: 0.7,
            child: None,
            now,
            confirm: None,
            gfilter: String::new(),
            metadata: Arc::new(Mutex::new(HashMap::new())),
            metadata_scanning: Arc::new(AtomicBool::new(false)),
            playlists: list_playlists(),
            new_name: None,
            confirm_pl: false,
            last_scan: Instant::now(),
            duplicate_groups: Vec::new(),
            pending_delete: None,
            covers: HashMap::new(),
            cover_order: VecDeque::new(),
            covers_missing: HashSet::new(),
            lyrics: Arc::new(Mutex::new("Pulsa la portada de la canción para buscar su letra.".into())),
        }
    }

    fn cover(&mut self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        if let Some(handle) = self.covers.get(path) { return Some(handle.clone()); }
        if self.covers_missing.contains(path) { return None; }
        let cache = home().join(".cache/teto-player/covers");
        let _ = fs::create_dir_all(&cache);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut hasher);
        let key = format!("{:016x}", hasher.finish());
        let image_path = cache.join(format!("{key}_thumb.jpg"));
        if !image_path.exists() {
            let _ = Command::new("ffmpeg").args(["-y", "-loglevel", "error", "-i"]).arg(path)
                .args(["-an", "-frames:v", "1", "-vf", "scale=256:256:force_original_aspect_ratio=decrease", "-threads", "1"]).arg(&image_path).output();
        }
        let Some(decoded) = image::open(&image_path).ok().map(|img| img.into_rgba8()) else {
            self.covers_missing.insert(path.to_path_buf());
            return None;
        };
        let size = [decoded.width() as usize, decoded.height() as usize];
        let handle = ctx.load_texture(format!("cover:{key}"), egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw()), egui::TextureOptions::LINEAR);
        if self.cover_order.len() >= 192 {
            if let Some(oldest) = self.cover_order.pop_front() { self.covers.remove(&oldest); }
        }
        self.cover_order.push_back(path.to_path_buf());
        self.covers.insert(path.to_path_buf(), handle.clone());
        Some(handle)
    }

    fn ensure_metadata_scan(&self) {
        let metadata = self.metadata.clone();
        let songs: Vec<_> = {
            let cached = metadata.lock().unwrap();
            self.songs.iter().filter(|path| !cached.contains_key(*path)).cloned().collect()
        };
        if songs.is_empty() { return; }
        if self.metadata_scanning.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() { return; }
        let scanning = self.metadata_scanning.clone();
        thread::spawn(move || {
            for path in songs {
                if metadata.lock().unwrap().contains_key(&path) { continue; }
                let value = tags(&path);
                metadata.lock().unwrap().insert(path, value);
            }
            scanning.store(false, Ordering::Release);
        });
    }

    fn open_lyrics(&mut self) {
        let now = self.now.lock().unwrap().clone();
        let lyrics = self.lyrics.clone();
        *lyrics.lock().unwrap() = "Buscando letra…".into();
        thread::spawn(move || {
            let (artist, title) = now.split_once(" - ").unwrap_or(("", now.as_str()));
            let url = format!("https://lrclib.net/api/search?track_name={}&artist_name={}", url_encode(title.trim()), url_encode(artist.trim()));
            let result = Command::new("curl").args(["-fsSL", "--max-time", "8", &url]).output()
                .ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string());
            let text = result.and_then(|json| {
                let value: serde_json::Value = serde_json::from_str(&json).ok()?;
                let first = value.as_array()?.first()?;
                first.get("syncedLyrics").and_then(|v| v.as_str()).or_else(|| first.get("plainLyrics").and_then(|v| v.as_str())).map(str::to_owned)
            }).unwrap_or_else(|| "No encontré la letra para esta canción.".into());
            *lyrics.lock().unwrap() = text;
        });
        self.view = View::Letras;
    }

    fn play_list(&mut self, mut list: Vec<PathBuf>, idx: usize) {
        if list.is_empty() {
            return;
        }
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let idx = idx.min(list.len() - 1);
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

    fn playlist_songs(&self, name: &str) -> Vec<PathBuf> {
        load_playlist(name)
            .iter()
            .map(|f| music_dir().join(f))
            .filter(|p| p.exists())
            .collect()
    }

    fn add_to_playlist(&self, name: &str, p: &PathBuf) {
        let mut v = load_playlist(name);
        let f = file_name(p);
        if !v.contains(&f) {
            v.push(f);
            save_playlist(name, &v);
        }
    }

    // ---------- vista: música ----------
    fn ui_music(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new("TU MÚSICA").small().color(egui::Color32::from_rgb(244, 166, 160)));
                ui.heading(egui::RichText::new("Escucha algo bonito").size(26.0).strong());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("{} canciones", self.songs.len())).color(egui::Color32::from_rgb(205, 178, 176)));
            });
        });
        ui.add_space(10.0);
        egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(43, 31, 34)).rounding(egui::Rounding::same(14.0)).inner_margin(egui::Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("⌕").size(22.0).color(egui::Color32::from_rgb(244, 166, 160)));
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Busca canciones o artistas…").desired_width(f32::INFINITY).frame(false));
            });
        });
        ui.add_space(8.0);

        let f = self.filter.to_lowercase();
        let pls = self.playlists.clone();
        let songs = self.songs.clone();
        let mut to_play: Option<usize> = None;
        let mut to_add: Option<(String, PathBuf)> = None;
        let mut play_cover = None;
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            for (i, p) in songs.iter().enumerate() {
                let name = song_name(p);
                if !f.is_empty() && !name.to_lowercase().contains(&f) {
                    continue;
                }
                egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(38, 28, 30)).rounding(egui::Rounding::same(11.0)).inner_margin(egui::Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (rect, response) = ui.allocate_exact_size(egui::vec2(42.0, 42.0), egui::Sense::click());
                        if ui.is_rect_visible(rect) {
                            if let Some(texture) = self.cover(ui.ctx(), p) {
                                ui.painter().image(texture.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0,0.0),egui::pos2(1.0,1.0)), egui::Color32::WHITE);
                            } else {
                                ui.painter().rect_filled(rect, 8.0, egui::Color32::from_rgb(99, 55, 59));
                                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "♪", egui::FontId::proportional(22.0), egui::Color32::from_rgb(255, 218, 211));
                            }
                        }
                        if response.clicked() { play_cover = Some(p.clone()); }
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(&name).strong().color(egui::Color32::from_rgb(250, 236, 232)));
                            ui.label(egui::RichText::new("En tu biblioteca").small().color(egui::Color32::from_rgb(183, 157, 157)));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Button::new("▶").fill(egui::Color32::from_rgb(244, 166, 160)).rounding(egui::Rounding::same(18.0))).clicked() { to_play = Some(i); }
                            if let Some(n) = add_menu(ui, &pls) { to_add = Some((n, p.clone())); }
                        });
                    });
                });
                ui.add_space(5.0);
            }
        });
        if let Some(path) = play_cover {
            let name = song_name(&path);
            *self.now.lock().unwrap() = name;
            self.open_lyrics();
        }
        if let Some(i) = to_play {
            let list = self.songs.clone();
            self.play_list(list, i);
        }
        if let Some((n, p)) = to_add {
            self.add_to_playlist(&n, &p);
        }
    }

    // ---------- vista: biblioteca ----------
    fn ui_gallery(&mut self, ui: &mut egui::Ui) {
        self.ensure_metadata_scan();
        ui.add_space(8.0);
        ui.heading(egui::RichText::new("Tu biblioteca").size(26.0).strong());
        ui.horizontal(|ui| {
            if ui.button("Actualizar").clicked() {
                self.songs = list_songs();
            }
            if ui.button("Buscar repetidos").clicked() {
                self.duplicate_groups = find_dup_groups(&self.songs);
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
        if !self.duplicate_groups.is_empty() {
                egui::CollapsingHeader::new(format!("{} grupos repetidos · liberar espacio", self.duplicate_groups.len()))
                    .default_open(true)
                    .show(ui, |ui| {
                        for group in &self.duplicate_groups {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} · {} copias", song_name(&group[0]), group.len()));
                                if ui.button("Borrar copias extra…").clicked() { self.pending_delete = Some(group.iter().skip(1).cloned().collect()); }
                            });
                        }
                        if let Some(paths) = self.pending_delete.clone() {
                            ui.colored_label(egui::Color32::from_rgb(255,190,150), format!("¿Borrar {} archivos? Se conservará la primera copia de cada grupo.", paths.len()));
                            ui.horizontal(|ui| {
                                if ui.button("Confirmar borrado").clicked() {
                                    for p in &paths { let _ = fs::remove_file(p); }
                                    self.pending_delete = None;
                                    self.songs = list_songs();
                                    self.duplicate_groups = find_dup_groups(&self.songs);
                                }
                                if ui.button("Cancelar").clicked() { self.pending_delete = None; }
                            });
                        }
                    });
        }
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

        let pls = self.playlists.clone();
        let mut ask: Option<PathBuf> = None;
        let mut del: Option<PathBuf> = None;
        let mut add: Option<(String, PathBuf)> = None;
        let mut cancel = false;
        let mut groups: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Vec<PathBuf>>> = Default::default();
        let metadata = self.metadata.lock().unwrap().clone();
        for p in &self.songs {
            let name = song_name(p);
            if !f.is_empty() && !name.to_lowercase().contains(&f) { continue; }
            let (artist, album) = metadata.get(p).cloned().unwrap_or_else(|| fallback_tags(p));
            groups.entry(artist).or_default().entry(album).or_default().push(p.clone());
        }
        if self.metadata_scanning.load(Ordering::Acquire) {
            ui.label("Organizando artistas y álbumes en segundo plano…");
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (artist, albums) in groups {
                egui::CollapsingHeader::new(egui::RichText::new(format!("♫  {artist}")).size(18.0).strong()).default_open(true).show(ui, |ui| {
                    for (album, tracks) in albums {
                        egui::CollapsingHeader::new(format!("▣  {album}  ·  {} canciones", tracks.len())).default_open(true).show(ui, |ui| {
                            for p in tracks {
                                let name = song_name(&p);
                                egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(38,28,30)).rounding(egui::Rounding::same(10.0)).inner_margin(egui::Margin::symmetric(10.0,7.0)).show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let (cover_rect, _) = ui.allocate_exact_size(egui::vec2(42.0,42.0), egui::Sense::hover());
                                        if ui.is_rect_visible(cover_rect) {
                                            if let Some(tex) = self.cover(ui.ctx(), &p) {
                                                ui.painter().image(tex.id(), cover_rect, egui::Rect::from_min_max(egui::pos2(0.0,0.0),egui::pos2(1.0,1.0)), egui::Color32::WHITE);
                                            } else {
                                                ui.painter().rect_filled(cover_rect, 6.0, egui::Color32::from_rgb(99,55,59));
                                                ui.painter().text(cover_rect.center(), egui::Align2::CENTER_CENTER, "♪", egui::FontId::proportional(20.0), egui::Color32::WHITE);
                                            }
                                        }
                                        ui.label(egui::RichText::new(&name).strong());
                                        if self.confirm.as_ref() == Some(&p) {
                                            if ui.button("Confirmar borrar").clicked() { del = Some(p.clone()); }
                                            if ui.button("Cancelar").clicked() { cancel = true; }
                                        } else if ui.button("⋯").clicked() { ask = Some(p.clone()); }
                                        if let Some(n) = add_menu(ui, &pls) { add = Some((n,p.clone())); }
                                    });
                                });
                            }
                        });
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
        if let Some((n, p)) = add {
            self.add_to_playlist(&n, &p);
        }
        if let Some(p) = del {
            let _ = std::fs::remove_file(&p);
            self.confirm = None;
            self.songs = list_songs();
        }
    }

    // ---------- vista: una playlist ----------
    fn ui_playlist(&mut self, ui: &mut egui::Ui, name: String) {
        ui.heading(name.clone());
        let songs = self.playlist_songs(&name);
        let mut play_all = false;
        let mut ask_del = false;
        let mut do_del = false;
        let mut no_del = false;
        ui.horizontal(|ui| {
            if ui.button("Tocar todo").clicked() {
                play_all = true;
            }
            if self.confirm_pl {
                ui.label("¿Borrar la playlist?");
                if ui.button("Sí").clicked() {
                    do_del = true;
                }
                if ui.button("No").clicked() {
                    no_del = true;
                }
            } else if ui.button("Borrar playlist").clicked() {
                ask_del = true;
            }
        });
        ui.label(format!("{} canciones", songs.len()));
        ui.separator();

        let mut to_play: Option<usize> = None;
        let mut to_remove: Option<String> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, p) in songs.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.button("Tocar").clicked() {
                        to_play = Some(i);
                    }
                    if ui.button("Quitar").clicked() {
                        to_remove = Some(file_name(p));
                    }
                    ui.label(song_name(p));
                });
            }
        });

        if let Some(i) = to_play {
            self.play_list(songs.clone(), i);
        }
        if play_all {
            self.play_list(songs.clone(), 0);
        }
        if let Some(f) = to_remove {
            let mut v = load_playlist(&name);
            v.retain(|x| x != &f);
            save_playlist(&name, &v);
        }
        if ask_del {
            self.confirm_pl = true;
        }
        if no_del {
            self.confirm_pl = false;
        }
        if do_del {
            delete_playlist(&name);
            self.confirm_pl = false;
            self.playlists = list_playlists();
            self.view = View::Musica;
        }
    }
}

impl eframe::App for Player {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_secs(2));
        // mira la carpeta cada 3 s (así ve lo que baja la ventana de descargas)
        if self.last_scan.elapsed() > Duration::from_secs(3) {
            self.songs = list_songs();
            self.playlists = list_playlists();
            self.last_scan = Instant::now();
        }

        let mut start_new = false;
        let mut create = false;
        let mut cancel_new = false;

        // ----- barra lateral -----
        egui::SidePanel::left("lado").exact_width(190.0).show(ctx, |ui| {
            ui.add_space(8.0);
            ui.heading("TETO PLAYER");
            ui.add_space(8.0);
            ui.selectable_value(&mut self.view, View::Musica, "Música");
            ui.selectable_value(&mut self.view, View::Biblioteca, "Biblioteca");
            ui.add_space(4.0);
            if ui.button("Descargas (ventana)").clicked() {
                open_downloads();
            }
            ui.separator();
            ui.label("Playlists");
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for n in self.playlists.clone() {
                    ui.selectable_value(&mut self.view, View::Playlist(n.clone()), n);
                }
            });
            ui.add_space(4.0);
            if let Some(s) = self.new_name.as_mut() {
                ui.text_edit_singleline(s);
                ui.horizontal(|ui| {
                    if ui.button("Crear").clicked() {
                        create = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        cancel_new = true;
                    }
                });
            } else if ui.button("+ Nueva playlist").clicked() {
                start_new = true;
            }
        });

        if start_new {
            self.new_name = Some(String::new());
        }
        if cancel_new {
            self.new_name = None;
        }
        if create {
            let name = self.new_name.clone().unwrap_or_default().trim().to_string();
            if !name.is_empty() {
                if !self.playlists.contains(&name) {
                    save_playlist(&name, &[]);
                }
                self.playlists = list_playlists();
                self.view = View::Playlist(name);
            }
            self.new_name = None;
        }

        // ----- barra de abajo: sonando + controles -----
        egui::TopBottomPanel::bottom("abajo").min_height(104.0).show(ctx, |ui| {
            let now = self.now.lock().unwrap().clone();
            let now = now.trim_start_matches(" - ").to_string();
            let current_cover_path = self.songs.iter().find(|p| now.contains(&song_name(p))).cloned();
            egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(48, 34, 37)).rounding(egui::Rounding::same(16.0)).inner_margin(egui::Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(58.0, 58.0), egui::Sense::click());
                    if let Some(path) = current_cover_path.as_ref() {
                        if let Some(texture) = self.cover(ui.ctx(), path) {
                            ui.painter().image(texture.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0,0.0),egui::pos2(1.0,1.0)), egui::Color32::WHITE);
                        } else {
                            ui.painter().rect_filled(rect, 12.0, egui::Color32::from_rgb(112, 59, 64));
                            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "♫", egui::FontId::proportional(28.0), egui::Color32::WHITE);
                        }
                    } else {
                        ui.painter().rect_filled(rect, 12.0, egui::Color32::from_rgb(112, 59, 64));
                        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "♫", egui::FontId::proportional(28.0), egui::Color32::from_rgb(255, 224, 217));
                    }
                    if response.clicked() { self.open_lyrics(); }
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("REPRODUCIENDO AHORA").small().color(egui::Color32::from_rgb(244, 166, 160)));
                        ui.label(egui::RichText::new(if now.is_empty() { "Nada sonando".to_string() } else { now.clone() }).strong().size(16.0));
                        if ui.add(egui::Slider::new(&mut self.volume, 0.0..=1.0).show_value(false).text("Volumen")).changed() {
                            let v = format!("{:.2}", self.volume);
                            ctl(&["volume", v.as_str()]);
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new("▶ / Ⅱ").fill(egui::Color32::from_rgb(244, 166, 160)).rounding(egui::Rounding::same(20.0))).clicked() { ctl(&["play-pause"]); }
                        if ui.button("⏭").clicked() { ctl(&["next"]); }
                        if ui.button("⏮").clicked() { ctl(&["previous"]); }
                        ui.checkbox(&mut self.shuffle, "Mezclar");
                    });
                });
            });
        });

        // ----- centro -----
        egui::CentralPanel::default().show(ctx, |ui| match self.view.clone() {
            View::Musica => self.ui_music(ui),
            View::Biblioteca => self.ui_gallery(ui),
            View::Letras => {
                ui.horizontal(|ui| {
                    if ui.button("← Volver").clicked() { self.view = View::Musica; }
                    ui.heading("Letra de la canción");
                });
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| { ui.label(egui::RichText::new(self.lyrics.lock().unwrap().clone()).size(18.0)); });
            }
            View::Playlist(n) => self.ui_playlist(ui, n),
        });
    }
}

// =====================================================
//  VENTANA DE DESCARGAS (teto-player --descargas)
// =====================================================
struct Downloader {
    query: String,
    status: Arc<Mutex<String>>,
    results: Arc<Mutex<Vec<(String, String)>>>,
    log: Arc<Mutex<Vec<String>>>,
    progress: Arc<Mutex<(u32, u32)>>,
}

impl Downloader {
    fn new() -> Self {
        Self {
            query: String::new(),
            status: Arc::new(Mutex::new(String::new())),
            results: Arc::new(Mutex::new(vec![])),
            log: Arc::new(Mutex::new(vec![])),
            progress: Arc::new(Mutex::new((0, 0))),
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
                "Listo. Ya aparece en el player.".to_string()
            } else {
                "Error al descargar (revisa yt-dlp, spotdl y ffmpeg).".to_string()
            };
        });
    }

    fn ui_download(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.label(egui::RichText::new("NUEVA MÚSICA").small().color(egui::Color32::from_rgb(244,166,160)));
        ui.heading(egui::RichText::new("Descubre y descarga").size(26.0).strong());
        ui.label(egui::RichText::new("Busca una canción o pega un enlace de YouTube o Spotify.").color(egui::Color32::from_rgb(195,170,169)));
        ui.add_space(10.0);
        let (d, t) = *self.progress.lock().unwrap();
        if t > 0 {
            let frac = d as f32 / t as f32;
            egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(48,34,37)).rounding(egui::Rounding::same(14.0)).inner_margin(egui::Margin::same(12.0)).show(ui, |ui| {
                ui.label("Descarga en curso");
                ui.add(egui::ProgressBar::new(frac).text(format!("{d}/{t}  ·  {}%", (frac * 100.0) as u32)));
            });
        }
        egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(43,31,34)).rounding(egui::Rounding::same(14.0)).inner_margin(egui::Margin::symmetric(12.0,9.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Nombre de canción o enlace…").desired_width(f32::INFINITY).frame(false));
                if ui.add(egui::Button::new("Buscar  ⌕").fill(egui::Color32::from_rgb(244,166,160))).clicked() {
            let q = self.query.trim().to_string();
            if q.starts_with("http") || q.starts_with("spotify:") {
                self.start_download(q);
            } else {
                self.start_search(q);
            }
                }
            });
        });
        ui.add_space(8.0);
        ui.label(egui::RichText::new(self.status.lock().unwrap().clone()).color(egui::Color32::from_rgb(244,190,180)));

        let res = self.results.lock().unwrap().clone();
        let mut to_dl: Option<String> = None;
        if !res.is_empty() {
            ui.label(egui::RichText::new("Resultados · pulsa para descargar").strong());
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for (t, id) in &res {
                    let clicked = egui::Frame::group(ui.style()).fill(egui::Color32::from_rgb(38,28,30)).rounding(egui::Rounding::same(10.0)).inner_margin(egui::Margin::symmetric(10.0,8.0)).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| { ui.label("♫"); ui.label(t); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { ui.label("＋"); }); });
                    }).response.interact(egui::Sense::click()).clicked();
                    if clicked {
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

impl eframe::App for Downloader {
    fn update(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("DESCARGAS");
            ui.separator();
            self.ui_download(ui);
        });
    }
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--descargas") {
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([460.0, 520.0])
                .with_app_id("teto-descargas"),
            ..Default::default()
        };
        return eframe::run_native(
            "DESCARGAS TETO",
            options,
            Box::new(|cc| {
                theme(&cc.egui_ctx);
                Ok(Box::new(Downloader::new()))
            }),
        );
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 620.0])
            .with_app_id("teto-player"),
        ..Default::default()
    };
    eframe::run_native(
        "TETO PLAYER",
        options,
        Box::new(|cc| {
            theme(&cc.egui_ctx);
            Ok(Box::new(Player::new()))
        }),
    )
}

fn norm_name(p: &PathBuf) -> String {
    let mut s = song_name(p).to_lowercase();
    for t in ["mp3m", ".mp3", "mp3", "(1)", "(2)", "(3)", "copia", "copy"] {
        s = s.replace(t, "");
    }
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn find_dup_groups(songs: &[PathBuf]) -> Vec<Vec<PathBuf>> {
    let mut m: HashMap<String, Vec<PathBuf>> = Default::default();
    for p in songs { m.entry(norm_name(p)).or_default().push(p.clone()); }
    let mut groups: Vec<Vec<PathBuf>> = m.into_values().filter(|v| v.len() > 1).collect();
    groups.sort_by_key(|g| song_name(&g[0]).to_lowercase());
    groups
}
