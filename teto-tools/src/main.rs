use gtk4 as gtk;
use gtk::prelude::*;
use gtk::glib;
use libadwaita as adw;
use adw::prelude::*;
use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const PACMAN_LOCK: &str = "/var/lib/pacman/db.lck";

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&c2) = chars.peek() {
                chars.next();
                if c2.is_ascii_alphabetic() { break; }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn run_ok(args: &[&str]) -> (bool, String) {
    match Command::new(args[0]).args(&args[1..]).output() {
        Ok(out) => {
            let mut s = String::from_utf8_lossy(&out.stdout).to_string();
            s.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.success(), strip_ansi(&s))
        }
        Err(e) => (false, format!("Error: {e}")),
    }
}

fn run_cmd(args: &[&str]) -> String {
    run_ok(args).1
}

// (paquetes de repos, paquetes del AUR). Err si falta checkupdates o falla.
fn pending_updates() -> Result<(String, String), String> {
    let repo_out = Command::new("checkupdates")
        .output()
        .map_err(|e| format!("No pude ejecutar checkupdates. Instala pacman-contrib: {e}"))?;
    let repo = match repo_out.status.code() {
        Some(0) | Some(2) => strip_ansi(&String::from_utf8_lossy(&repo_out.stdout)),
        code => {
            let stdout = strip_ansi(&String::from_utf8_lossy(&repo_out.stdout));
            let stderr = strip_ansi(&String::from_utf8_lossy(&repo_out.stderr));
            return Err(format!("checkupdates fallo con codigo {:?}: {}{}", code, stdout, stderr));
        }
    };
    Ok((repo, pending_aur_updates()?))
}

fn pending_aur_updates() -> Result<String, String> {
    let output = Command::new("yay")
        .arg("-Qua")
        .output()
        .map_err(|e| format!("No pude ejecutar yay -Qua para consultar el AUR: {e}"))?;
    classify_yay_updates(
        output.status.code(),
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
    )
}

fn classify_yay_updates(code: Option<i32>, stdout: &str, stderr: &str) -> Result<String, String> {
    let stdout = strip_ansi(stdout);
    let stderr = strip_ansi(stderr);
    match code {
        Some(0) => Ok(stdout),
        Some(1) if stdout.trim().is_empty() && stderr.trim().is_empty() => Ok(String::new()),
        _ => Err(format!("yay -Qua fallo con codigo {:?}: {}{}", code, stdout, stderr)),
    }
}

fn run_yay_upgrade() -> Result<String, String> {
    let output = Command::new("yay")
        .args(["-Sua", "--noconfirm", "--sudo", "pkexec"])
        .output()
        .map_err(|e| format!("No pude ejecutar yay -Sua: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        return Ok(format!("{}{}", stdout, stderr));
    }
    Err(format!(
        "yay -Sua fallo con codigo {:?}: {}{}",
        output.status.code(),
        stdout,
        stderr
    ))
}

fn count_lines(s: &str) -> usize {
    s.lines().filter(|l| !l.trim().is_empty()).count()
}

fn foreign_pkgs() -> Result<HashSet<String>, String> {
    let output = Command::new("pacman")
        .args(["-Qmq"])
        .output()
        .map_err(|e| format!("No pude ejecutar pacman -Qmq: {e}"))?;
    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout));
    let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
    match output.status.code() {
        Some(0) => {}
        Some(1) if stdout.trim().is_empty() && stderr.trim().is_empty() => {
            return Ok(HashSet::new());
        }
        code => {
            return Err(format!(
                "pacman -Qmq fallo con codigo {:?}: {}{}",
                code, stdout, stderr
            ));
        }
    }
    Ok(stdout
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect())
}

// Para cada paquete de repos pendiente, que paquetes externos dependen de el
fn impact(repo_pending: &str) -> Result<String, String> {
    let foreign = foreign_pkgs()?;
    if foreign.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    for line in repo_pending.lines() {
        let name = line.split_whitespace().next().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let output = Command::new("pactree")
            .args(["-r", "-u", name])
            .output()
            .map_err(|e| format!("No pude ejecutar pactree para {name}: {e}"))?;
        let deps = strip_ansi(&String::from_utf8_lossy(&output.stdout));
        let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
        if !output.status.success() {
            return Err(format!(
                "pactree fallo para {name} con codigo {:?}: {}{}",
                output.status.code(),
                deps,
                stderr
            ));
        }
        let hit: Vec<&str> = deps
            .lines()
            .map(str::trim)
            .filter(|line| *line != name && foreign.contains(*line))
            .collect();
        if !hit.is_empty() {
            out.push_str(&format!("  {} -> {}\n", name, hit.join(", ")));
        }
    }
    Ok(out)
}

// Paquetes que checkrebuild detecta como afectados. La salida es repo<TAB>paquete.
fn stale_packages() -> Result<Vec<String>, String> {
    let output = Command::new("checkrebuild")
        .output()
        .map_err(|e| format!("No pude ejecutar checkrebuild. Instala rebuild-detector: {e}"))?;
    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout));
    let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
    if !output.status.success() {
        return Err(format!(
            "checkrebuild fallo con codigo {:?}: {}{}",
            output.status.code(),
            stdout,
            stderr
        ));
    }
    parse_stale_output(&stdout)
}

fn parse_stale_output(out: &str) -> Result<Vec<String>, String> {
    let mut packages = Vec::new();
    for line in out.lines().filter(|line| !line.trim().is_empty()) {
        let invalid = || format!("Formato inesperado de checkrebuild: {line:?}");
        let mut fields = line.split('\t');
        let repo = fields.next().unwrap_or_default();
        let package = fields.next().unwrap_or_default();
        if fields.next().is_some()
            || repo.is_empty()
            || repo.chars().any(char::is_whitespace)
            || package.is_empty()
            || package.starts_with(['-', '.'])
            || !package
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_@.+-".contains(c))
        {
            return Err(invalid());
        }
        packages.push(package.to_string());
    }
    packages.sort();
    packages.dedup();
    Ok(packages)
}

fn arch_news() -> String {
    let (_, out) = run_ok(&["yay", "-Pw"]);
    out.lines().take(12).collect::<Vec<_>>().join("\n")
}

fn reboot_needed() -> bool {
    let rel = run_cmd(&["uname", "-r"]);
    !Path::new(&format!("/usr/lib/modules/{}", rel.trim())).exists()
}

fn confirm<F: Fn() + 'static>(
    anchor: &gtk::Button,
    heading: &str,
    body: &str,
    accept: &str,
    destructive: bool,
    on_accept: F,
) {
    let dialog = adw::MessageDialog::builder()
        .heading(heading)
        .body(body)
        .build();
    if let Some(root) = anchor.root() {
        if let Some(window) = root.downcast_ref::<gtk::Window>() {
            dialog.set_transient_for(Some(window));
        }
    }
    dialog.add_response("cancel", "Cancelar");
    dialog.add_response("confirm", accept);
    dialog.set_response_appearance(
        "confirm",
        if destructive {
            adw::ResponseAppearance::Destructive
        } else {
            adw::ResponseAppearance::Suggested
        },
    );
    dialog.set_default_response(Some("cancel"));
    dialog.connect_response(None, move |d, response| {
        if response == "confirm" {
            on_accept();
        }
        d.close();
    });
    dialog.present();
}

fn run_background_job<F>(buf: gtk::TextBuffer, button: gtk::Button, job: F)
where
    F: FnOnce() -> String + Send + 'static,
{
    button.set_sensitive(false);
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let _ = tx.send(job());
    });
    glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
        Ok(result) => {
            buf.set_text(&result);
            button.set_sensitive(true);
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            buf.set_text("Snapper termino sin devolver resultado.");
            button.set_sensitive(true);
            glib::ControlFlow::Break
        }
    });
}

fn run_background_command(buf: gtk::TextBuffer, button: gtk::Button, args: Vec<String>) {
    run_background_job(buf, button, move || {
        let Some(program) = args.first() else {
            return "No se especifico un comando.".to_string();
        };
        match Command::new(program).args(&args[1..]).output() {
            Ok(output) => {
                let mut result = String::from_utf8_lossy(&output.stdout).to_string();
                result.push_str(&String::from_utf8_lossy(&output.stderr));
                let result = strip_ansi(&result);
                if output.status.success() {
                    if result.trim().is_empty() {
                        format!("{program} termino correctamente sin salida.")
                    } else {
                        result
                    }
                } else {
                    let status = output.status.code()
                        .map(|code| format!("codigo {code}"))
                        .unwrap_or_else(|| "termino por senal".to_string());
                    if result.trim().is_empty() {
                        format!("{program} fallo ({status}) sin mensaje de error.")
                    } else {
                        format!("{program} fallo ({status}):\n{result}")
                    }
                }
            }
            Err(error) => format!("No se pudo ejecutar {program}: {error}"),
        }
    });
}

fn build_respaldos_page(output: &gtk::TextView) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.set_margin_top(20);
    page.set_margin_bottom(20);
    page.set_margin_start(20);
    page.set_margin_end(20);

    let btn_crear = gtk::Button::with_label("Crear snapshot");
    let btn_listar = gtk::Button::with_label("Listar snapshots");
    let nota_restauracion = gtk::Label::new(Some(
        "La restauracion esta desactivada: undochange puede dejar archivos y la base de pacman en versiones distintas. El rollback arrancable requiere verificar subvolumenes y configuracion de arranque.",
    ));
    nota_restauracion.set_wrap(true);
    nota_restauracion.set_xalign(0.0);
    let btn_volver = gtk::Button::with_label("Restauracion desactivada por seguridad");
    btn_volver.set_sensitive(false);
    btn_volver.set_tooltip_text(Some(
        "No se habilitara hasta validar una recuperacion completa en una VM equivalente.",
    ));

    let buf = output.buffer();
    {
        let buf = buf.clone();
        let button = btn_crear.clone();
        btn_crear.connect_clicked(move |_| {
            run_background_command(
                buf.clone(),
                button.clone(),
                ["pkexec", "snapper", "-c", "root", "create", "-d", "manual teto-tools"]
                    .into_iter().map(str::to_string).collect(),
            );
        });
    }
    {
        let buf = buf.clone();
        let button = btn_listar.clone();
        btn_listar.connect_clicked(move |_| {
            run_background_command(
                buf.clone(),
                button.clone(),
                ["pkexec", "snapper", "-c", "root", "list"]
                    .into_iter().map(str::to_string).collect(),
            );
        });
    }

    page.append(&btn_crear);
    page.append(&btn_listar);
    page.append(&nota_restauracion);
    page.append(&btn_volver);
    page
}

enum Msg {
    Append(String),
    Warn(String),
    Updates(bool),
    Rebuild(bool),
    Done,
}

#[derive(Clone, Copy)]
enum Task {
    Search,
    Update,
    Rebuild,
}

fn run_search(tx: mpsc::Sender<Msg>) {
    let send = |s: String| { let _ = tx.send(Msg::Append(s)); };
    if Path::new(PACMAN_LOCK).exists() {
        let _ = tx.send(Msg::Warn("Hay otro pacman en marcha (db.lck). Espera a que termine.".into()));
        let _ = tx.send(Msg::Updates(false));
        let _ = tx.send(Msg::Rebuild(false));
        let _ = tx.send(Msg::Done);
        return;
    }
    send("Buscando actualizaciones (repos + AUR)...\n".into());
    let (repo, aur) = match pending_updates() {
        Ok(result) => result,
        Err(error) => {
            let _ = tx.send(Msg::Warn(error));
            let _ = tx.send(Msg::Updates(false));
            let _ = tx.send(Msg::Rebuild(false));
            let _ = tx.send(Msg::Done);
            return;
        }
    };
    let n_repo = count_lines(&repo);
    let n_aur = count_lines(&aur);
    send("Revisando paquetes que requieren reconstruccion...\n".into());
    let stale = match stale_packages() {
        Ok(packages) => Some(packages),
        Err(error) => {
            send(format!("No pude comprobar paquetes afectados: {error}\n"));
            let _ = tx.send(Msg::Warn(error));
            None
        }
    };

    if n_repo + n_aur == 0 && stale.as_ref().is_some_and(Vec::is_empty) {
        send("\nNo hay actualizaciones ni paquetes afectados por reconstruccion.\n".into());
        let _ = tx.send(Msg::Updates(false));
        let _ = tx.send(Msg::Rebuild(false));
        let _ = tx.send(Msg::Done);
        return;
    }
    if n_repo > 0 {
        send(format!("\n== {n_repo} paquetes de los repos por actualizar ==\n{repo}"));
        match impact(&repo) {
            Ok(imp) if imp.is_empty() => {
                send("No hay dependencias externas detectadas.\n".into());
            }
            Ok(imp) => send(format!("Paquetes externos afectados:\n{imp}")),
            Err(error) => {
                send(format!("No pude comprobar dependencias externas: {error}\n"));
                let _ = tx.send(Msg::Warn(error));
            }
        }
    }
    if n_aur > 0 {
        send(format!("\n== {n_aur} paquetes del AUR por actualizar ==\n{aur}"));
    }
    if let Some(stale) = stale.as_ref().filter(|packages| !packages.is_empty()) {
        send(format!(
            "\n== Paquetes que checkrebuild marca para reconstruccion ==\n{}\n",
            stale.join("\n")
        ));
    }
    let news = arch_news();
    if !news.trim().is_empty() {
        send(format!("\n== Noticias de Arch ==\n{news}\n"));
    }
    let _ = tx.send(Msg::Updates(n_repo + n_aur > 0));
    let _ = tx.send(Msg::Rebuild(stale.as_ref().is_some_and(|p| !p.is_empty())));
    let _ = tx.send(Msg::Done);
}


fn run_update(tx: mpsc::Sender<Msg>) {
    let send = |s: String| { let _ = tx.send(Msg::Append(s)); };
    let abort = |message: &str| {
        let _ = tx.send(Msg::Warn(message.to_string()));
        let _ = tx.send(Msg::Updates(false));
        let _ = tx.send(Msg::Rebuild(false));
        let _ = tx.send(Msg::Done);
    };
    if Path::new(PACMAN_LOCK).exists() {
        abort("Hay otro pacman en marcha (db.lck). No se hizo nada.");
        return;
    }
    match pending_updates() {
        Ok((repo, aur)) if repo.trim().is_empty() && aur.trim().is_empty() => {
            send("El sistema ya esta al dia. No se hizo nada.\n".into());
            let _ = tx.send(Msg::Updates(false));
            let _ = tx.send(Msg::Rebuild(false));
            let _ = tx.send(Msg::Done);
            return;
        }
        Ok(_) => {}
        Err(error) => {
            abort(&error);
            return;
        }
    }
    send("== 1) Revisando que todo este bien ANTES ==\n".into());
    let (health_ok, health_output) = run_ok(&["teto-check-shell"]);
    send(health_output.clone());
    if !health_ok || health_output.contains("AVISO") {
        abort("La comprobacion previa fallo o detecto un problema. No se actualizo nada.");
        return;
    }
    send("\n== 2) Creando snapshot de respaldo ==\n".into());
    let (snap_ok, snap_output) = run_ok(&[
        "pkexec", "snapper", "-c", "root", "create", "-d", "antes de actualizar",
    ]);
    send(snap_output);
    if !snap_ok {
        abort("No se pudo crear el snapshot. Se cancelo la actualizacion.");
        return;
    }
    send("\n== 3) pacman -Syu ==\n".into());
    let (pac_ok, pac_output) = run_ok(&["pkexec", "pacman", "-Syu", "--noconfirm"]);
    send(pac_output);
    if !pac_ok {
        abort("pacman fallo. El snapshot no garantiza un rollback arrancable.");
        return;
    }
    send("\n== 4) Comprobando y actualizando AUR ==\n".into());
    let aur_result = match pending_aur_updates() {
        Ok(aur) if aur.trim().is_empty() => {
            Ok("No hay paquetes del AUR por actualizar.".to_string())
        }
        Ok(_) => run_yay_upgrade(),
        Err(error) => Err(error),
    };
    match &aur_result {
        Ok(output) => send(output.clone()),
        Err(error) => send(error.clone()),
    }
    send("\n== 5) Buscando paquetes que requieren reconstruccion ==\n".into());
    let stale = match stale_packages() {
        Ok(packages) => {
            if packages.is_empty() {
                send("Nada desfasado.\n".into());
            } else {
                send(format!("{}\n", packages.join("\n")));
            }
            Some(packages)
        }
        Err(error) => {
            send(format!("No pude comprobar paquetes afectados: {error}\n"));
            None
        }
    };
    send("\n== 6) Revisando que todo siga bien DESPUES ==\n".into());
    let (health_ok, health_output) = run_ok(&["teto-check-shell"]);
    send(health_output.clone());
    let mut warnings = Vec::new();
    if aur_result.is_err() {
        warnings.push("Fallaron la consulta o actualizacion del AUR.".to_string());
    }
    if stale.as_ref().is_some_and(|packages| !packages.is_empty()) {
        warnings.push("Quedaron paquetes que requieren una revision o reconstruccion.".to_string());
    }
    if stale.is_none() {
        warnings.push("No pude verificar si quedaron paquetes afectados.".to_string());
    }
    if !health_ok {
        warnings.push("No pude completar la comprobacion de Caelestia despues de actualizar.".to_string());
    } else if health_output.contains("AVISO") {
        warnings.push("Caelestia quedo roto tras actualizar; Teto Tools no ofrece rollback arrancable.".to_string());
    }
    if reboot_needed() {
        warnings.push("Se actualizo el kernel: reinicia el PC cuando puedas.".to_string());
    }
    if !warnings.is_empty() {
        let _ = tx.send(Msg::Warn(warnings.join("\n")));
    } else {
        send("\nListo, todo salio bien.\n".into());
    }
    let _ = tx.send(Msg::Updates(false));
    let _ = tx.send(Msg::Rebuild(stale.as_ref().is_some_and(|p| !p.is_empty())));
    let _ = tx.send(Msg::Done);
}


fn run_rebuild(tx: mpsc::Sender<Msg>) {
    let send = |s: String| { let _ = tx.send(Msg::Append(s)); };
    let abort = |message: &str| {
        let _ = tx.send(Msg::Warn(message.to_string()));
        let _ = tx.send(Msg::Updates(false));
        let _ = tx.send(Msg::Rebuild(false));
        let _ = tx.send(Msg::Done);
    };
    if Path::new(PACMAN_LOCK).exists() {
        abort("Hay otro pacman en marcha (db.lck). No se hizo nada.");
        return;
    }
    send("Buscando paquetes que requieren reconstruccion...\n".into());
    let stale = match stale_packages() {
        Ok(packages) => packages,
        Err(error) => {
            abort(&format!("No pude comprobar paquetes afectados: {error}"));
            return;
        }
    };
    if stale.is_empty() {
        send("No hay nada que reconstruir. No se hizo nada.\n".into());
        let _ = tx.send(Msg::Rebuild(false));
        let _ = tx.send(Msg::Done);
        return;
    }
    send(format!("Se van a reconstruir:\n{}\n", stale.join("\n")));
    send("\n== Creando snapshot de respaldo ==\n".into());
    let (snap_ok, snap_output) = run_ok(&[
        "pkexec", "snapper", "-c", "root", "create", "-d", "antes de reconstruir",
    ]);
    send(snap_output);
    if !snap_ok {
        abort("No se pudo crear el snapshot. No se reconstruyo nada.");
        return;
    }
    send("\n== Reconstruyendo con yay ==\n".into());
    let mut args: Vec<&str> = vec![
        "yay", "-S", "--rebuild", "--noconfirm", "--sudo", "pkexec",
    ];
    for package in &stale {
        args.push(package);
    }
    let (ok, output) = run_ok(&args);
    send(output);
    if !ok {
        abort("La reconstruccion fallo; el snapshot no garantiza rollback arrancable.");
        return;
    }
    let still = match stale_packages() {
        Ok(packages) => packages,
        Err(error) => {
            abort(&format!("No pude verificar si quedaron paquetes afectados: {error}"));
            return;
        }
    };
    let _ = tx.send(Msg::Rebuild(!still.is_empty()));
    if still.is_empty() {
        send("\nListo. Reinicia la barra o la sesion para usar las versiones nuevas.\n".into());
    } else {
        let _ = tx.send(Msg::Warn(format!("Siguen afectados: {}", still.join(", "))));
    }
    let _ = tx.send(Msg::Done);
}


fn start_task(
    task: Task,
    buf: gtk::TextBuffer,
    warning: gtk::Label,
    btn_buscar: gtk::Button,
    btn_act: gtk::Button,
    btn_reb: gtk::Button,
) {
    let mut act_state = btn_act.is_sensitive();
    let mut reb_state = btn_reb.is_sensitive();

    btn_buscar.set_sensitive(false);
    btn_buscar.set_label("Trabajando...");
    btn_act.set_sensitive(false);
    btn_reb.set_sensitive(false);
    warning.set_visible(false);
    buf.set_text("");

    let (tx, rx) = mpsc::channel::<Msg>();

    thread::spawn(move || match task {
        Task::Search => run_search(tx),
        Task::Update => run_update(tx),
        Task::Rebuild => run_rebuild(tx),
    });

    glib::timeout_add_local(Duration::from_millis(100), move || {
        let mut done = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Append(s) => {
                    let mut end = buf.end_iter();
                    buf.insert(&mut end, &s);
                }
                Msg::Warn(s) => {
                    warning.set_label(&s);
                    warning.add_css_class("error");
                    warning.set_visible(true);
                }
                Msg::Updates(found) => {
                    act_state = found;
                }
                Msg::Rebuild(found) => {
                    reb_state = found;
                }
                Msg::Done => {
                    btn_buscar.set_sensitive(true);
                    btn_buscar.set_label("Buscar actualizaciones");
                    btn_act.set_sensitive(act_state);
                    btn_reb.set_sensitive(reb_state);
                    done = true;
                }
            }
        }
        if done { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
    });
}

fn build_actualizar_page(output: &gtk::TextView, warning: &gtk::Label) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    page.set_margin_top(20);
    page.set_margin_bottom(20);
    page.set_margin_start(20);
    page.set_margin_end(20);

    let btn_buscar = gtk::Button::with_label("Buscar actualizaciones");
    let btn_act = gtk::Button::with_label("Actualizar sistema (respaldo + pacman + yay)");
    let btn_reb = gtk::Button::with_label("Reconstruir desfasados");
    btn_act.set_sensitive(false);
    btn_reb.set_sensitive(false);

    let buf = output.buffer();

    {
        let buf = buf.clone();
        let warning = warning.clone();
        let act = btn_act.clone();
        let reb = btn_reb.clone();
        btn_buscar.connect_clicked(move |b| {
            start_task(Task::Search, buf.clone(), warning.clone(), b.clone(), act.clone(), reb.clone());
        });
    }
    {
        let buf = buf.clone();
        let warning = warning.clone();
        let buscar = btn_buscar.clone();
        let reb = btn_reb.clone();
        btn_act.connect_clicked(move |b| {
            let buf = buf.clone();
            let warning = warning.clone();
            let buscar = buscar.clone();
            let reb = reb.clone();
            let act = b.clone();
            confirm(
                b,
                "¿Actualizar el sistema?",
                "Crea un respaldo y corre pacman -Syu + yay -Sua. Puede tardar varios minutos. No apagues el PC.",
                "Actualizar",
                false,
                move || {
                    start_task(Task::Update, buf.clone(), warning.clone(), buscar.clone(), act.clone(), reb.clone());
                },
            );
        });
    }
    {
        let buf = buf.clone();
        let warning = warning.clone();
        let buscar = btn_buscar.clone();
        let act = btn_act.clone();
        btn_reb.connect_clicked(move |b| {
            let buf = buf.clone();
            let warning = warning.clone();
            let buscar = buscar.clone();
            let act = act.clone();
            let reb = b.clone();
            confirm(
                b,
                "¿Reconstruir paquetes desfasados?",
                "Crea un respaldo y reconstruye con yay los paquetes que quedaron desfasados. Puede tardar varios minutos.",
                "Reconstruir",
                false,
                move || {
                    start_task(Task::Rebuild, buf.clone(), warning.clone(), buscar.clone(), act.clone(), reb.clone());
                },
            );
        });
    }

    page.append(&btn_buscar);
    page.append(&btn_act);
    page.append(&btn_reb);
    page
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("com.teto.tools")
        .build();

    app.connect_activate(|app| {
        let output = gtk::TextView::new();
        output.set_editable(false);
        output.set_wrap_mode(gtk::WrapMode::Word);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&output));
        scroll.set_vexpand(true);
        scroll.set_min_content_height(150);

        let warning = gtk::Label::new(None);
        warning.set_visible(false);
        warning.set_wrap(true);

        let stack = adw::ViewStack::new();
        stack.set_vexpand(false);
        stack.set_vhomogeneous(false);
        stack.add_titled(&build_respaldos_page(&output), Some("respaldos"), "Respaldos");
        stack.add_titled(&build_actualizar_page(&output, &warning), Some("actualizar"), "Actualizar");

        let switcher = adw::ViewSwitcher::new();
        switcher.set_stack(Some(&stack));
        switcher.set_policy(adw::ViewSwitcherPolicy::Wide);

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&switcher));

        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&header);
        content.append(&stack);
        content.append(&warning);
        content.append(&scroll);

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Teto Tools")
            .default_width(500)
            .default_height(450)
            .content(&content)
            .build();

        window.present();
    });

    app.run()
}

#[cfg(test)]
mod tests {
    use super::{classify_yay_updates, count_lines, parse_stale_output, strip_ansi};

    #[test]
    fn limpia_colores_ansi() {
        assert_eq!(strip_ansi("\u{1b}[31mrojo\u{1b}[0m"), "rojo");
    }

    #[test]
    fn cuenta_lineas_no_vacias() {
        assert_eq!(count_lines("a\n\n b \n"), 2);
    }

    #[test]
    fn extrae_segunda_columna_de_checkrebuild() {
        let output = "core\tglibc\nextra\topenssl\ncore\tglibc\n";
        assert_eq!(parse_stale_output(output).unwrap(), vec!["glibc", "openssl"]);
    }

    #[test]
    fn salida_vacia_significa_sin_paquetes_afectados() {
        assert!(parse_stale_output("\n  \n").unwrap().is_empty());
    }

    #[test]
    fn rechaza_filas_invalidas() {
        for output in ["core glibc", "core\t", "\tglibc", "core\tglibc\textra"] {
            assert!(parse_stale_output(output).is_err());
        }
    }

    #[test]
    fn yay_sin_salida_y_codigo_uno_es_sin_actualizaciones() {
        assert_eq!(classify_yay_updates(Some(1), "", "").unwrap(), "");
    }

    #[test]
    fn yay_codigo_cero_entrega_lista() {
        assert_eq!(
            classify_yay_updates(Some(0), "pkg 1 -> 2\n", "").unwrap(),
            "pkg 1 -> 2\n"
        );
    }

    #[test]
    fn yay_con_error_no_es_interpretado_como_sin_actualizaciones() {
        assert!(classify_yay_updates(Some(1), "", "fallo de red").is_err());
        assert!(classify_yay_updates(Some(2), "", "").is_err());
    }
}
