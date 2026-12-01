// Código compartido entre ALARMA TETO y TETO PLAYER
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}
pub fn music_dir() -> PathBuf {
    home().join("Music/ALARMA-TETO")
}
pub fn conf_dir() -> PathBuf {
    home().join(".config/alarma-teto")
}
pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn list_songs() -> Vec<PathBuf> {
    let _ = fs::create_dir_all(music_dir());
    let mut v: Vec<PathBuf> = fs::read_dir(music_dir())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().map_or(false, |x| x == "mp3"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

pub fn song_name(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().to_string()
}
pub fn file_name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().to_string()
}

pub fn spawn_detached(mut cmd: Command) {
    if let Ok(mut c) = cmd.spawn() {
        thread::spawn(move || {
            let _ = c.wait();
        });
    }
}

// ---------- alarmas ----------
#[derive(Clone, PartialEq)]
pub struct Alarm {
    pub hour: u32,
    pub min: u32,
    pub enabled: bool,
    pub days: u8, // bits: lunes=0 ... domingo=6
    pub song: String, // nombre de archivo; vacío = todas (aleatorio)
    pub label: String,
}

impl Alarm {
    pub fn new() -> Self {
        Self { hour: 6, min: 30, enabled: true, days: 127, song: String::new(), label: "Alarma".into() }
    }
}

pub fn load_alarms() -> Vec<Alarm> {
    let s = fs::read_to_string(conf_dir().join("alarms.conf")).unwrap_or_default();
    s.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split('\t').collect();
            if p.len() < 6 {
                return None;
            }
            Some(Alarm {
                hour: p[0].parse().ok()?,
                min: p[1].parse().ok()?,
                enabled: p[2] == "1",
                days: p[3].parse().unwrap_or(127),
                song: p[4].to_string(),
                label: p[5].to_string(),
            })
        })
        .collect()
}

pub fn save_alarms(v: &[Alarm]) {
    let _ = fs::create_dir_all(conf_dir());
    let s: String = v
        .iter()
        .map(|a| {
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                a.hour,
                a.min,
                if a.enabled { 1 } else { 0 },
                a.days,
                a.song.replace('\t', " "),
                a.label.replace(['\t', '\n'], " ")
            )
        })
        .collect();
    let _ = fs::write(conf_dir().join("alarms.conf"), s);
}

// ---------- internet (yt-dlp) ----------
pub fn yt_search(q: &str) -> Option<Vec<(String, String)>> {
    let out = Command::new("yt-dlp")
        .args(["--flat-playlist", "--print", "%(title)s\t%(id)s"])
        .arg(format!("ytsearch10:Kasane Teto {q}"))
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let (t, i) = l.rsplit_once('\t')?;
                Some((t.to_string(), i.to_string()))
            })
            .collect(),
    )
}

pub fn yt_download(target: &str, mut on_line: impl FnMut(String)) -> bool {
    let dir = music_dir();
    let _ = fs::create_dir_all(&dir);
    let child = Command::new("yt-dlp")
        .args(["-x", "--audio-format", "mp3", "--embed-metadata", "--embed-thumbnail", "--newline", "-o"])
        .arg(dir.join("%(title)s.%(ext)s"))
        .arg(target)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    match child {
        Ok(mut c) => {
            if let Some(out) = c.stdout.take() {
                for line in BufReader::new(out).lines().flatten() {
                    on_line(line);
                }
            }
            c.wait().map(|s| s.success()).unwrap_or(false)
        }
        Err(_) => false,
    }
}

// ---------- descarga inteligente: salta lo que ya tienes ----------
fn norm_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub fn yt_download_smart(target: &str, mut on_line: impl FnMut(String)) -> bool {
    let mut have: Vec<String> = list_songs()
        .iter()
        .filter_map(|p| p.file_stem().map(|s| norm_name(&s.to_string_lossy())))
        .collect();

    let out = Command::new("yt-dlp")
        .args(["--flat-playlist", "--print", "%(title)s\t%(id)s"])
        .arg(target)
        .output();
    let items: Vec<(String, String)> = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| {
                let (t, i) = l.rsplit_once('\t')?;
                Some((t.to_string(), i.to_string()))
            })
            .collect(),
        _ => {
            on_line("No pude leer la lista (¿internet / yt-dlp?)".to_string());
            return false;
        }
    };
    if items.is_empty() {
        on_line("No encontré nada para descargar".to_string());
        return false;
    }

    let total = items.len();
    let (mut bajadas, mut saltadas, mut fallas) = (0, 0, 0);
    for (n, (title, id)) in items.iter().enumerate() {
        let key = norm_name(title);
        if !key.is_empty() && have.contains(&key) {
            saltadas += 1;
            on_line(format!("Ya la tienes, salto ({}/{}): {}", n + 1, total, title));
            continue;
        }
        on_line(format!("Descargando ({}/{}): {}", n + 1, total, title));
        let url = format!("https://www.youtube.com/watch?v={id}");
        if yt_download(&url, |_| {}) {
            bajadas += 1;
            have.push(key);
        } else {
            fallas += 1;
            on_line(format!("Error con: {}", title));
        }
    }
    on_line(format!("Listo: {bajadas} nuevas, {saltadas} ya las tenías, {fallas} con error"));
    fallas == 0
}

// ---------- mezcla usando la hora como semilla ----------
pub fn shuffle_by_time(v: &mut Vec<PathBuf>) {
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut x: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(88172645463325252);
    x ^= 0x9E3779B97F4A7C15;
    if x == 0 {
        x = 88172645463325252;
    }
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for i in (1..v.len()).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}
// ---------- Spotify (vía spotdl) ----------
pub fn is_spotify(s: &str) -> bool {
    s.contains("open.spotify.com/") || s.starts_with("spotify:")
}

pub fn spotify_download(url: &str, mut on_line: impl FnMut(String)) -> bool {
    let dir = music_dir();
    let _ = fs::create_dir_all(&dir);
    let out = format!("{}/{{artists}} - {{title}}", dir.display());
    let spotdl = format!("{}/.local/bin/spotdl", std::env::var("HOME").unwrap_or_default());
    let child = Command::new(&spotdl)
        .args(["download", url, "--format", "mp3", "--overwrite", "skip", "--simple-tui", "--output", &out])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn();
    match child {
        Ok(mut c) => {
            if let Some(o) = c.stdout.take() {
                for line in BufReader::new(o).lines().flatten() {
                    on_line(line);
                }
            }
            c.wait().map(|s| s.success()).unwrap_or(false)
        }
        Err(_) => false,
    }
}

pub fn download_any(target: &str, on_line: impl FnMut(String)) -> bool {
    if is_spotify(target) {
        spotify_download(target, on_line)
    } else {
        yt_download_smart(target, on_line)
    }
}

// ---------- playlists ----------
pub fn playlists_dir() -> PathBuf {
    conf_dir().join("playlists")
}

fn pl_path(name: &str) -> PathBuf {
    let clean: String = name.chars().filter(|c| !matches!(c, '/' | '\\' | '\0')).collect();
    playlists_dir().join(format!("{}.txt", clean.trim()))
}

pub fn list_playlists() -> Vec<String> {
    let _ = fs::create_dir_all(playlists_dir());
    let mut v: Vec<String> = fs::read_dir(playlists_dir())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().map_or(false, |x| x == "txt"))
                .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

// nombres de archivo (con .mp3) que tiene la playlist
pub fn load_playlist(name: &str) -> Vec<String> {
    fs::read_to_string(pl_path(name))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

pub fn save_playlist(name: &str, files: &[String]) {
    let _ = fs::create_dir_all(playlists_dir());
    let _ = fs::write(pl_path(name), files.join("\n"));
}

pub fn delete_playlist(name: &str) {
    let _ = fs::remove_file(pl_path(name));
}