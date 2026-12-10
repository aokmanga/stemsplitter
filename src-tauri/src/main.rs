#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;

use std::io::Read;
use std::process::{Command, Stdio};
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
struct StemPaths {
    vocals: String,
    bass: String,
    drums: String,
    other: String,
    guitar: String,
    piano: String,
    output_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SplitProgress {
    status: String,
    message: String,
    #[serde(default)]
    percent: Option<f32>,
}

#[derive(Debug, Serialize, Deserialize)]
struct AppConfig {
    library_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionInfo {
    name: String,
    path: String,
    duration: f64,      // secondi, ricavati dal primo stem
    date: String,       // ISO 8601
    stems: StemPaths,
}

// ── Config ────────────────────────────────────────────────────────

fn home_dir() -> String {
    tauri::api::path::home_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn which_binary(name: &str) -> Option<String> {
    let tool = if cfg!(windows) { "where" } else { "which" };
    let out = Command::new(tool).arg(name).output().ok()?;
    if !out.status.success() { return None; }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let first = text.lines().next()?.trim().to_string();
    if first.is_empty() { None } else { Some(first) }
}

fn config_path() -> PathBuf {
    tauri::api::path::config_dir()
        .unwrap_or_default()
        .join("StemSplitter/config.json")
}

fn default_library_path() -> String {
    tauri::api::path::download_dir()
        .unwrap_or_default()
        .join("StemSplitter")
        .to_string_lossy()
        .to_string()
}

#[tauri::command]
fn get_config() -> AppConfig {
    let path = config_path();
    if let Ok(data) = std::fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<AppConfig>(&data) {
            return cfg;
        }
    }
    AppConfig { library_path: default_library_path() }
}

#[tauri::command]
fn save_config(library_path: String) -> Result<(), String> {
    let path = config_path();
    std::fs::create_dir_all(path.parent().unwrap())
        .map_err(|e| e.to_string())?;
    let cfg = AppConfig { library_path };
    let data = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, data).map_err(|e| e.to_string())
}

// ── Sessions ──────────────────────────────────────────────────────

/// Programma incluso nell'app (externalBin di Tauri): sta nella stessa
/// cartella dell'eseguibile, senza il suffisso del sistema.
fn bundled_binary(name: &str) -> Option<String> {
    let file = if cfg!(windows) { format!("{}.exe", name) } else { name.to_string() };
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join(file);
    if p.exists() { Some(p.to_string_lossy().to_string()) } else { None }
}

/// Copia di yt-dlp nella cartella dati dell'app: è scrivibile, quindi si può
/// aggiornare (dentro l'app no). Se esiste ha la precedenza su quella inclusa.
fn user_yt_dlp() -> PathBuf {
    let file = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };
    tauri::api::path::config_dir()
        .unwrap_or_default()
        .join("StemSplitter/bin")
        .join(file)
}

fn yt_dlp_path() -> Option<String> {
    let u = user_yt_dlp();
    if u.exists() { return Some(u.to_string_lossy().to_string()); }
    find_binary("yt-dlp")
}

/// Cerca un eseguibile (ffmpeg, ffprobe...) nei percorsi comuni di macOS,
/// poi nel PATH. Le app grafiche non ereditano il PATH del terminale,
/// quindi i percorsi fissi vengono controllati per primi.
fn find_binary(name: &str) -> Option<String> {
    let home = home_dir();
    let file = if cfg!(windows) { format!("{}.exe", name) } else { name.to_string() };
    // 1) Programma incluso nell'app (accanto all'eseguibile): ha la precedenza
    if let Some(p) = bundled_binary(name) { return Some(p); }
    let dirs = [
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
        "/opt/local/bin".to_string(),
        "/usr/bin".to_string(),
        "/opt/homebrew/Caskroom/miniconda/base/bin".to_string(),
        format!("{}/miniconda3/bin", home),
        format!("{}/miniforge3/bin", home),
        format!("{}/.local/bin", home),
    ];
    for d in dirs.iter() {
        let p = Path::new(d).join(&file);
        if p.exists() { return Some(p.to_string_lossy().to_string()); }
    }
    which_binary(name)
}

/// Legge la durata in secondi di un file audio tramite ffprobe
fn get_duration(path: &Path) -> f64 {
    let ffprobe = match find_binary("ffprobe") {
        Some(p) => p,
        None => return 0.0,
    };
    let out = Command::new(ffprobe)
        .args(&["-v", "quiet", "-show_entries", "format=duration",
                "-of", "default=noprint_wrappers=1:nokey=1",
                path.to_str().unwrap_or("")])
        .output();
    if let Ok(o) = out {
        if let Ok(s) = String::from_utf8(o.stdout) {
            return s.trim().parse::<f64>().unwrap_or(0.0);
        }
    }
    0.0
}

/// Converte secondi Unix in data UTC "YYYY-MM-DDTHH:MM:SSZ" (ISO 8601).
/// Algoritmo "civil from days" (calendario gregoriano corretto, anni bisestili inclusi).
fn iso_from_secs(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let (h, m, sec) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, m, sec)
}

/// Data di modifica di un file in formato ISO 8601 UTC (la UI la mostra in ora locale)
fn get_mtime_iso(path: &Path) -> String {
    if let Ok(meta) = std::fs::metadata(path) {
        if let Ok(mtime) = meta.modified() {
            if let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH) {
                return iso_from_secs(dur.as_secs());
            }
        }
    }
    String::new()
}

#[tauri::command]
fn list_sessions(library_path: String) -> Vec<SessionInfo> {
    let lib = PathBuf::from(&library_path);
    let mut sessions = Vec::new();

    let entries = match std::fs::read_dir(&lib) {
        Ok(e) => e,
        Err(_) => return sessions,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() { continue; }

        let name = path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if name.starts_with('.') { continue; }

        // Controlla che ci siano almeno vocals.mp3 e drums.mp3
        let vocals = path.join("vocals.mp3");
        let drums  = path.join("drums.mp3");
        let bass   = path.join("bass.mp3");
        let other  = path.join("other.mp3");
        let guitar = path.join("guitar.mp3");
        let piano  = path.join("piano.mp3");
        let opt = |p: &PathBuf| if p.exists() { p.to_string_lossy().to_string() } else { String::new() };
        if !vocals.exists() || !drums.exists() { continue; }

        let duration = get_duration(&vocals);
        let date = get_mtime_iso(&vocals);

        sessions.push(SessionInfo {
            name,
            path: path.to_string_lossy().to_string(),
            duration,
            date,
            stems: StemPaths {
                vocals: vocals.to_string_lossy().to_string(),
                bass:   bass.to_string_lossy().to_string(),
                drums:  drums.to_string_lossy().to_string(),
                other:  other.to_string_lossy().to_string(),
                guitar: opt(&guitar),
                piano:  opt(&piano),
                output_dir: path.to_string_lossy().to_string(),
            },
        });
    }

    // Ordina per data decrescente (più recente prima)
    sessions.sort_by(|a, b| b.date.cmp(&a.date));
    sessions
}

#[tauri::command]
fn delete_session(library_path: String, session_path: String) -> Result<(), String> {
    let lib = std::fs::canonicalize(&library_path).map_err(|e| format!("Libreria non valida: {}", e))?;
    let sess = std::fs::canonicalize(&session_path).map_err(|e| format!("Cartella non valida: {}", e))?;
    // Sicurezza: solo una cartella direttamente dentro la libreria, che contenga davvero degli stem
    if sess.parent() != Some(lib.as_path()) {
        return Err("La cartella non è dentro la libreria".into());
    }
    if !sess.join("vocals.mp3").exists() {
        return Err("Non sembra una cartella di stem: non la cancello".into());
    }
    std::fs::remove_dir_all(&sess).map_err(|e| format!("Impossibile eliminare: {}", e))
}

// ── Dialogs ───────────────────────────────────────────────────────

#[tauri::command]
async fn pick_audio_file(window: tauri::Window) -> Result<(), String> {
    let win = window.clone();
    tauri::api::dialog::FileDialogBuilder::new()
        .set_title("Seleziona file audio")
        .add_filter("Audio", &["mp3", "wav", "flac", "m4a", "ogg", "aac", "aiff", "opus", "wma"])
        .pick_file(move |path| {
            match path {
                Some(p) => { win.emit("file-selected", p.to_string_lossy().to_string()).ok(); }
                None    => { win.emit("file-selected", serde_json::Value::Null).ok(); }
            }
        });
    Ok(())
}

#[tauri::command]
async fn pick_output_dir(window: tauri::Window) -> Result<(), String> {
    let win = window.clone();
    tauri::api::dialog::FileDialogBuilder::new()
        .set_title("Seleziona cartella libreria")
        .pick_folder(move |path| {
            match path {
                Some(p) => { win.emit("dir-selected", p.to_string_lossy().to_string()).ok(); }
                None    => { win.emit("dir-selected", serde_json::Value::Null).ok(); }
            }
        });
    Ok(())
}

// ── Demucs ────────────────────────────────────────────────────────

fn find_demucs_path() -> Option<String> {
    let name = if cfg!(target_os = "macos") { "demucs-mlx" } else { "demucs" };
    find_tool_path(name)
}

/// Ambiente Python privato dell'app (creato da scripts/install-env.sh)
fn env_dir() -> PathBuf {
    tauri::api::path::config_dir()
        .unwrap_or_default()
        .join("StemSplitter/python")
}

/// Se il programma sta nell'ambiente privato dell'app, isola Python dalle
/// librerie utente (~/Library/Python) e aggiunge ffmpeg incluso al PATH.
fn prep_tool_env(cmd: &mut Command, tool: &str, ffmpeg: &str) {
    if Path::new(tool).starts_with(env_dir()) {
        cmd.env("PYTHONNOUSERSITE", "1");
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(dir) = Path::new(ffmpeg).parent() { paths.push(dir.to_path_buf()); }
    if let Some(cur) = std::env::var_os("PATH") { paths.extend(std::env::split_paths(&cur)); }
    if let Ok(np) = std::env::join_paths(paths) { cmd.env("PATH", np); }
}

fn find_tool_path(name: &str) -> Option<String> {
    let home = home_dir();
    let file = if cfg!(windows) { format!("{}.exe", name) } else { name.to_string() };
    // L'ambiente privato dell'app ha la precedenza
    let own = env_dir().join(if cfg!(windows) { "Scripts" } else { "bin" }).join(&file);
    if own.exists() { return Some(own.to_string_lossy().to_string()); }
    let dirs = vec![
        "/opt/homebrew/Caskroom/miniconda/base/bin".to_string(),
        format!("{}/miniconda3/bin", home),
        format!("{}/opt/miniconda3/bin", home),
        format!("{}/miniforge3/bin", home),
        format!("{}/anaconda3/bin", home),
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
        format!("{}/Library/Python/3.13/bin", home),
        format!("{}/.local/bin", home),
        format!("{}/miniconda3/Scripts", home),
        format!("{}/anaconda3/Scripts", home),
    ];
    for d in &dirs {
        let p = Path::new(d).join(&file);
        if p.exists() { return Some(p.to_string_lossy().to_string()); }
    }
    which_binary(name)
}

#[tauri::command]
fn check_demucs() -> Result<String, String> {
    match find_demucs_path() {
        Some(path) => {
            let version = Command::new(&path).arg("--version").output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            Ok(format!("found:{}|{}", path, version))
        }
        None => Err("Demucs non trovato".to_string()),
    }
}

/// Cerca una percentuale tipo "45%" (barra tqdm) in un pezzo di testo
fn parse_percent(text: &str) -> Option<f32> {
    let idx = text.rfind('%')?;
    let before = &text[..idx];
    let digits: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let v: f32 = digits.parse().ok()?;
    if (0.0..=100.0).contains(&v) { Some(v) } else { None }
}

fn emit_progress(window: &tauri::Window, status: &str, message: &str, percent: Option<f32>) {
    window.emit("demucs-progress", SplitProgress {
        status: status.to_string(),
        message: message.to_string(),
        percent,
    }).ok();
}

#[tauri::command]
async fn run_demucs(
    input_path: String,
    output_dir: String,
    engine: Option<String>,
    window: tauri::Window,
) -> Result<StemPaths, String> {
    // Il lavoro pesante gira su un thread dedicato: non blocca l'app
    tauri::async_runtime::spawn_blocking(move || run_demucs_blocking(input_path, output_dir, engine,window))
        .await
        .map_err(|e| format!("Errore interno: {}", e))?
}

fn run_demucs_blocking(
    input_path: String,
    output_dir: String,
    engine: Option<String>,
    window: tauri::Window,
) -> Result<StemPaths, String> {
    emit_progress(&window, "starting", "Avvio separazione tracce...", None);

    let input = Path::new(&input_path);
    let filename_stem = input.file_stem().and_then(|s| s.to_str())
        .ok_or("Nome file non valido")?.to_string();

    let use_roformer = engine.as_deref() == Some("roformer");
    let demucs_path = if use_roformer {
        find_tool_path("mlx-audio-separator").ok_or("mlx-audio-separator non trovato.")?
    } else {
        find_demucs_path().ok_or("Demucs non trovato.")?
    };
    // Controllo ffmpeg PRIMA di separare: evita minuti di lavoro inutile
    let ffmpeg_path = find_binary("ffmpeg")
        .ok_or("ffmpeg non trovato. Installalo e riavvia l'app.")?;

    std::fs::create_dir_all(&output_dir)
        .map_err(|e| format!("Impossibile creare cartella output: {}", e))?;

    emit_progress(&window, "running", "Separazione in corso... (qualche minuto)", None);

    let mut cmd = Command::new(&demucs_path);
    if use_roformer {
        let rdir = PathBuf::from(&output_dir).join(&filename_stem);
        std::fs::create_dir_all(&rdir)
            .map_err(|e| format!("Impossibile creare cartella brano: {}", e))?;
        cmd.args(&["-m", "BS-Roformer-SW.ckpt", "--output_format", "MP3", "--output_dir"])
            .arg(&rdir)
            .arg(&input_path);
    } else {
        if cfg!(target_os = "macos") {
            cmd.args(&["--prefetch-tracks", "0"]);
        }
        cmd.args(&["-o", &output_dir, &input_path]);
    }
    prep_tool_env(&mut cmd, &demucs_path, &ffmpeg_path);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()
        .map_err(|e| format!("Errore avvio demucs: {}", e))?;

    // stdout letto in un thread a parte (evita blocchi se il buffer si riempie)
    let stdout_pipe = child.stdout.take();
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut o) = stdout_pipe {
            let mut bytes = Vec::new();
            o.read_to_end(&mut bytes).ok();
            buf = String::from_utf8_lossy(&bytes).to_string();
        }
        buf
    });

    // stderr letto a pezzi: da qui si ricava la percentuale reale
    let mut stderr_all = String::new();
    let mut last_percent: f32 = -1.0;
    if let Some(mut e) = child.stderr.take() {
        let mut chunk = [0u8; 4096];
        let mut carry = String::new();
        loop {
            match e.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let text = String::from_utf8_lossy(&chunk[..n]).to_string();
                    stderr_all.push_str(&text);
                    if stderr_all.len() > 8000 {
                        let mut cut = stderr_all.len() - 6000;
                        while !stderr_all.is_char_boundary(cut) { cut += 1; }
                        stderr_all = stderr_all[cut..].to_string();
                    }
                    let joined = format!("{}{}", carry, text);
                    if let Some(p) = parse_percent(&joined) {
                        if (p - last_percent).abs() >= 1.0 {
                            last_percent = p;
                            emit_progress(&window, "running",
                                &format!("Separazione in corso... {:.0}%", p), Some(p));
                        }
                    }
                    let mut start = joined.len().saturating_sub(8);
                    while !joined.is_char_boundary(start) { start += 1; }
                    carry = joined[start..].to_string();
                }
            }
        }
    }

    let status = child.wait().map_err(|e| format!("Errore attesa demucs-mlx: {}", e))?;
    let stdout_all = stdout_thread.join().unwrap_or_default();

    if !status.success() {
        return Err(format!("Demucs fallito:\nSTDERR: {}\nSTDOUT: {}", stderr_all, stdout_all));
    }

    let stem_dir = PathBuf::from(&output_dir).join(&filename_stem);
    if use_roformer {
        for name in &["vocals", "drums", "bass", "other", "guitar", "piano"] {
            let from = stem_dir.join(format!("{}_({})_BS-Roformer-SW.mp3", filename_stem, name));
            let to = stem_dir.join(format!("{}.mp3", name));
            if from.exists() { std::fs::rename(&from, &to).ok(); }
        }
    }
    if !cfg!(target_os = "macos") {
        // demucs classico salva in <output>/htdemucs/<brano>: lo sposto in <output>/<brano>
        let model_dir = PathBuf::from(&output_dir).join("htdemucs").join(&filename_stem);
        if model_dir.exists() {
            std::fs::remove_dir_all(&stem_dir).ok();
            std::fs::rename(&model_dir, &stem_dir)
                .map_err(|e| format!("Impossibile spostare gli stem: {}", e))?;
            std::fs::remove_dir(PathBuf::from(&output_dir).join("htdemucs")).ok();
        }
    }

    emit_progress(&window, "converting", "Conversione in MP3...", Some(100.0));

    let mut failed: Vec<String> = Vec::new();
    for stem_name in &["vocals", "drums", "bass", "other", "guitar", "piano"] {
        let wav = stem_dir.join(format!("{}.wav", stem_name));
        let mp3 = stem_dir.join(format!("{}.mp3", stem_name));
        if wav.exists() {
            let ok = Command::new(&ffmpeg_path)
                .arg("-y").arg("-i").arg(&wav)
                .arg("-q:a").arg("2")
                .arg(&mp3)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            // Il wav si cancella SOLO se l'mp3 è stato creato davvero
            if ok && mp3.exists() {
                std::fs::remove_file(&wav).ok();
            } else {
                failed.push(stem_name.to_string());
            }
        }
    }

    let done_msg = if failed.is_empty() {
        "Separazione completata!".to_string()
    } else {
        format!("Completata, ma conversione MP3 fallita per: {} (file WAV conservati)", failed.join(", "))
    };
    emit_progress(&window, "done", &done_msg, Some(100.0));

    let find_stem = |name: &str| -> String {
        for ext in &["mp3", "wav", "flac"] {
            let p = stem_dir.join(format!("{}.{}", name, ext));
            if p.exists() { return p.to_string_lossy().to_string(); }
        }
        stem_dir.join(format!("{}.mp3", name)).to_string_lossy().to_string()
    };

    Ok(StemPaths {
        vocals: find_stem("vocals"),
        bass:   find_stem("bass"),
        drums:  find_stem("drums"),
        other:  find_stem("other"),
        guitar: if stem_dir.join("guitar.mp3").exists() { find_stem("guitar") } else { String::new() },
        piano:  if stem_dir.join("piano.mp3").exists()  { find_stem("piano") }  else { String::new() },
        output_dir: stem_dir.to_string_lossy().to_string(),
    })
}

// ── Audio ─────────────────────────────────────────────────────────

#[tauri::command]
fn read_audio_file(path: String) -> Result<String, String> {
    let bytes = std::fs::read(&path).map_err(|e| format!("Errore lettura {}: {}", path, e))?;
    Ok(base64_encode(&bytes))
}

#[tauri::command]
fn get_audio_info(path: String) -> Result<serde_json::Value, String> {
    let ffprobe = find_binary("ffprobe").ok_or("ffprobe non trovato")?;
    let output = Command::new(ffprobe)
        .args(&["-v", "quiet", "-print_format", "json", "-show_streams", "-show_format", &path])
        .output().map_err(|e| format!("ffprobe non trovato: {}", e))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).to_string());
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("Parse error: {}", e))
}

const ANALYZE_SCRIPT: &str = include_str!("../../scripts/analyze_structure.py");

/// Analizza la struttura del brano (sezioni, battute) con scripts/analyze_structure.py.
/// Ritorna il JSON del risultato (scritto anche in <sessione>/analysis.json).
#[tauri::command]
async fn analyze_structure(session_dir: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || analyze_structure_blocking(session_dir))
        .await
        .map_err(|e| e.to_string())?
}

fn analyze_structure_blocking(session_dir: String) -> Result<String, String> {
    run_analysis_script("analyze_structure.py", ANALYZE_SCRIPT, session_dir)
}

const CHORDS_SCRIPT: &str = include_str!("../../scripts/analyze_chords.py");

/// Riconosce gli accordi (uno per battito) con scripts/analyze_chords.py.
/// Ritorna il JSON del risultato (scritto anche in <sessione>/chords.json).
#[tauri::command]
async fn analyze_chords(session_dir: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        run_analysis_script("analyze_chords.py", CHORDS_SCRIPT, session_dir)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn run_analysis_script(script_name: &str, script_src: &str, session_dir: String) -> Result<String, String> {
    let py_name = if cfg!(windows) { "python" } else { "python3" };
    let python = find_tool_path(py_name).ok_or("Python non trovato.")?;
    let ffmpeg = find_binary("ffmpeg").ok_or("ffmpeg non trovato.")?;
    let tmp = std::env::temp_dir().join("stemsplitter_analysis");
    std::fs::create_dir_all(&tmp).map_err(|e| format!("Cartella temporanea: {}", e))?;
    let script = tmp.join(script_name);
    std::fs::write(&script, script_src).map_err(|e| format!("Scrittura script: {}", e))?;
    let work = tmp.join(format!("work_{}", script_name.trim_end_matches(".py")));
    let _ = std::fs::remove_dir_all(&work);

    // ffmpeg nel PATH del processo Python (serve anche alle librerie audio)
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Some(dir) = Path::new(&ffmpeg).parent() { paths.push(dir.to_path_buf()); }
    if let Some(cur) = std::env::var_os("PATH") { paths.extend(std::env::split_paths(&cur)); }
    let new_path = std::env::join_paths(paths).map_err(|e| e.to_string())?;

    let mut pcmd = Command::new(&python);
    pcmd.arg(&script)
        .args(&["--session", &session_dir, "--ffmpeg", &ffmpeg, "--work", &work.to_string_lossy()])
        .env("PATH", new_path);
    if Path::new(&python).starts_with(env_dir()) { pcmd.env("PYTHONNOUSERSITE", "1"); }
    let output = pcmd
        .output()
        .map_err(|e| format!("Impossibile avviare Python: {}", e))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let tail: Vec<&str> = err.lines().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(format!("Analisi fallita:\n{}", tail.join("\n")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

// ── Primo avvio: installazione dei motori (ambiente Python privato) ──

const INSTALL_ENV_SCRIPT: &str = include_str!("../../scripts/install-env.sh");

#[derive(Serialize)]
struct EnvStatus { supported: bool, e4: bool, e6: bool, base: bool, needs_setup: bool }

#[derive(Clone, Serialize)]
struct EnvProgress { kind: String, text: String }

fn env_has_pkg(pkg: &str) -> bool {
    if let Ok(rd) = std::fs::read_dir(env_dir().join("lib")) {
        for e in rd.flatten() {
            if e.path().join("site-packages").join(pkg).exists() { return true; }
        }
    }
    false
}

/// Dice all'interfaccia se i motori ci sono (ovunque, anche fuori dall'app) e se
/// serve la schermata di primo avvio. L'installazione guidata è solo per Mac Apple Silicon.
#[tauri::command]
fn env_status() -> EnvStatus {
    let supported = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let e4 = find_tool_path("demucs-mlx").is_some();
    let e6 = find_tool_path("mlx-audio-separator").is_some();
    let base = env_has_pkg("allin1_infer") && env_has_pkg("librosa");
    EnvStatus { supported, e4, e6, base, needs_setup: supported && !e4 && !e6 }
}

fn emit_env(window: &tauri::Window, kind: &str, text: &str) {
    let _ = window.emit("env-progress", EnvProgress { kind: kind.to_string(), text: text.to_string() });
}

#[tauri::command]
async fn env_install(components: Vec<String>, window: tauri::Window) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || env_install_blocking(components, window))
        .await
        .map_err(|e| format!("Errore interno: {}", e))?
}

fn env_install_blocking(components: Vec<String>, window: tauri::Window) -> Result<(), String> {
    use std::io::BufRead;
    use std::sync::{Arc, Mutex};

    let tmp = std::env::temp_dir().join("stemsplitter_setup");
    std::fs::create_dir_all(&tmp).map_err(|e| format!("Cartella temporanea: {}", e))?;
    let script = tmp.join("install-env.sh");
    std::fs::write(&script, INSTALL_ENV_SCRIPT).map_err(|e| format!("Scrittura script: {}", e))?;

    let mut args: Vec<String> = vec!["base".into()];
    for c in components.iter() {
        if c == "4" || c == "6" { args.push(c.clone()); }
    }
    args.push("models".into());

    let ffmpeg = find_binary("ffmpeg").unwrap_or_default();
    let mut child = Command::new("/bin/bash")
        .arg(&script)
        .args(&args)
        .env("FFMPEG", &ffmpeg)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Impossibile avviare l'installazione: {}", e))?;

    let tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut pipes: Vec<Box<dyn Read + Send>> = Vec::new();
    if let Some(p) = child.stdout.take() { pipes.push(Box::new(p)); }
    if let Some(p) = child.stderr.take() { pipes.push(Box::new(p)); }
    let mut handles = Vec::new();
    for p in pipes {
        let w = window.clone();
        let t = tail.clone();
        handles.push(std::thread::spawn(move || {
            let mut rd = std::io::BufReader::new(p);
            let mut buf: Vec<u8> = Vec::new();
            loop {
                buf.clear();
                match rd.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let line = String::from_utf8_lossy(&buf).trim().to_string();
                if line.is_empty() { continue; }
                if let Some(rest) = line.strip_prefix("##STEP## ") {
                    emit_env(&w, "step", rest);
                } else {
                    emit_env(&w, "line", &line);
                    let mut g = t.lock().unwrap();
                    g.push(line);
                    if g.len() > 12 { g.remove(0); }
                }
            }
        }));
    }
    let status = child.wait().map_err(|e| format!("Errore attesa installazione: {}", e))?;
    for h in handles { let _ = h.join(); }
    if status.success() {
        emit_env(&window, "done", "");
        Ok(())
    } else {
        let t = tail.lock().unwrap().join("\n");
        Err(format!("Installazione non riuscita:\n{}", t))
    }
}

#[tauri::command]
fn read_text_file(path: String) -> Result<String, String> {
    std::fs::read_to_string(&path).map_err(|e| format!("Errore lettura {}: {}", path, e))
}

#[tauri::command]
fn write_text_file(path: String, content: String) -> Result<(), String> {
    std::fs::write(&path, content).map_err(|e| format!("Errore scrittura {}: {}", path, e))
}

fn base64_encode(bytes: &[u8]) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 { chunk[1] as usize } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as usize } else { 0 };
        result.push(CHARS[b0 >> 2] as char);
        result.push(CHARS[((b0 & 3) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 { result.push(CHARS[((b1 & 0xf) << 2) | (b2 >> 6)] as char); } else { result.push('='); }
        if chunk.len() > 2 { result.push(CHARS[b2 & 0x3f] as char); } else { result.push('='); }
    }
    result
}

// ── YouTube (yt-dlp) ──────────────────────────────────────────────

fn sanitize_name(s: &str) -> String {
    let cleaned: String = s.chars()
        .map(|c| if "/\\:*?\"<>|%".contains(c) || c.is_control() { ' ' } else { c })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches('.').to_string()
}

fn yt_path_env(ffmpeg: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(dir) = Path::new(ffmpeg).parent() { parts.push(dir.to_string_lossy().to_string()); }
    parts.push("/opt/homebrew/bin".into());
    parts.push("/usr/local/bin".into());
    parts.push("/usr/bin".into());
    parts.push("/bin".into());
    parts.join(":")
}

fn yt_version_of(path: &str) -> String {
    Command::new(path).arg("--version").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

#[tauri::command]
fn yt_dlp_version() -> Result<String, String> {
    let p = yt_dlp_path().ok_or("yt-dlp non trovato.")?;
    let v = yt_version_of(&p);
    if v.is_empty() { Err("Impossibile leggere la versione di yt-dlp".into()) } else { Ok(v) }
}

#[tauri::command]
async fn update_yt_dlp() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| -> Result<String, String> {
        let mut p = yt_dlp_path().ok_or("yt-dlp non trovato.")?;
        // Se è quello incluso nell'app, lavora su una copia nella cartella dati
        if bundled_binary("yt-dlp").as_deref() == Some(p.as_str()) {
            let u = user_yt_dlp();
            std::fs::create_dir_all(u.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::copy(&p, &u).map_err(|e| format!("Copia di yt-dlp non riuscita: {}", e))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&u, std::fs::Permissions::from_mode(0o755));
            }
            p = u.to_string_lossy().to_string();
        }
        let before = yt_version_of(&p);
        let via_brew = p.starts_with("/opt/homebrew") || p.starts_with("/usr/local");
        let out = (if via_brew {
            let brew = find_binary("brew").ok_or("Homebrew non trovato")?;
            Command::new(brew).args(&["upgrade", "yt-dlp"])
                .env("PATH", "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin")
                .output()
        } else {
            Command::new(&p).arg("-U").output()
        }).map_err(|e| format!("Errore aggiornamento: {}", e))?;
        let after = yt_version_of(&p);
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).to_string();
            let tail: String = err.chars().rev().take(400).collect::<Vec<_>>().into_iter().rev().collect();
            return Err(format!("Aggiornamento non riuscito: {}", tail.trim()));
        }
        if before == after { Ok(format!("Già aggiornato ({})", after)) }
        else { Ok(format!("Aggiornato: {} → {}", before, after)) }
    }).await.map_err(|e| format!("Errore interno: {}", e))?
}

#[tauri::command]
async fn download_youtube(url: String, name: String, window: tauri::Window) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || download_youtube_blocking(url, name, window))
        .await
        .map_err(|e| format!("Errore interno: {}", e))?
}

fn download_youtube_blocking(url: String, name: String, window: tauri::Window) -> Result<String, String> {
    let url = url.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Indirizzo non valido".into());
    }
    let name = sanitize_name(&name);
    if name.is_empty() { return Err("Nome non valido".into()); }
    let yt = yt_dlp_path().ok_or("yt-dlp non trovato.")?;
    let ffmpeg = find_binary("ffmpeg").ok_or("ffmpeg non trovato.")?;

    let dir = std::env::temp_dir().join("stemsplitter-youtube");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Impossibile creare la cartella: {}", e))?;
    let target = dir.join(format!("{}.mp3", name));
    let _ = std::fs::remove_file(&target);
    let template = dir.join(format!("{}.%(ext)s", name));

    emit_progress(&window, "starting", "Download da YouTube...", None);

    let mut child = Command::new(&yt)
        .args(&["--no-playlist", "-x", "--audio-format", "mp3", "--audio-quality", "0",
                "--newline", "--ffmpeg-location", ffmpeg.as_str(), "-o"])
        .arg(template.to_string_lossy().to_string())
        .arg(&url)
        .env("PATH", yt_path_env(&ffmpeg))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Impossibile avviare yt-dlp: {}", e))?;

    let stderr_pipe = child.stderr.take();
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut e) = stderr_pipe {
            let mut bytes = Vec::new();
            e.read_to_end(&mut bytes).ok();
            buf = String::from_utf8_lossy(&bytes).to_string();
        }
        buf
    });

    let mut last_percent: f32 = -1.0;
    if let Some(o) = child.stdout.take() {
        for line in std::io::BufRead::lines(std::io::BufReader::new(o)).flatten() {
            if line.starts_with("[download]") {
                if let Some(p) = parse_percent(&line) {
                    if (p - last_percent).abs() >= 1.0 {
                        last_percent = p;
                        emit_progress(&window, "running",
                            &format!("Download da YouTube... {:.0}%", p), Some(p));
                    }
                }
            } else if line.starts_with("[ExtractAudio]") {
                emit_progress(&window, "converting", "Conversione in MP3...", Some(100.0));
            }
        }
    }

    let status = child.wait().map_err(|e| format!("Errore attesa yt-dlp: {}", e))?;
    let err_all = stderr_thread.join().unwrap_or_default();
    if !status.success() {
        let tail: String = err_all.chars().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect();
        return Err(format!("yt-dlp ha fallito:\n{}", tail.trim()));
    }
    if !target.exists() {
        return Err("Download finito ma il file mp3 non è stato trovato".into());
    }
    Ok(target.to_string_lossy().to_string())
}


// ── Motore audio nativo (src/native-audio.js) ─────────────────────

#[tauri::command]
fn audio_init(engine: tauri::State<audio::Engine>) -> Result<audio::Status, String> {
    engine.init()
}

#[tauri::command]
async fn audio_load(
    engine: tauri::State<'_, audio::Engine>,
    stems: Vec<(String, String)>,
) -> Result<audio::LoadInfo, String> {
    let e = tauri::State::inner(&engine).clone();
    tauri::async_runtime::spawn_blocking(move || e.load(stems))
        .await
        .map_err(|e| format!("Errore interno: {}", e))?
}

#[tauri::command]
fn audio_play(engine: tauri::State<audio::Engine>, pos: f64, loop_a: f64, loop_b: f64, loop_on: bool) {
    engine.play(pos, loop_a, loop_b, loop_on);
}

#[tauri::command]
fn audio_pause(engine: tauri::State<audio::Engine>) -> f64 {
    engine.pause()
}

#[tauri::command]
fn audio_set_gain(engine: tauri::State<audio::Engine>, name: String, gain: f32) {
    engine.set_gain(&name, gain);
}

#[tauri::command]
fn audio_set_master(engine: tauri::State<audio::Engine>, gain: f32) {
    engine.set_master(gain);
}

#[tauri::command]
async fn audio_render(
    engine: tauri::State<'_, audio::Engine>,
    tempo: f64,
    pitch: i32,
) -> Result<(), String> {
    let e = tauri::State::inner(&engine).clone();
    tauri::async_runtime::spawn_blocking(move || e.render(tempo, pitch))
        .await
        .map_err(|e| format!("Errore interno: {}", e))?
}

#[tauri::command]
fn audio_clear_render(engine: tauri::State<audio::Engine>) {
    engine.clear_render();
}

#[tauri::command]
fn audio_cancel_render(engine: tauri::State<audio::Engine>) {
    engine.cancel_render();
}

#[tauri::command]
fn audio_status(engine: tauri::State<audio::Engine>) -> audio::Status {
    engine.status()
}

fn main() {
    tauri::Builder::default()
        .manage(audio::Engine::new())
        .invoke_handler(tauri::generate_handler![
            get_config,
            save_config,
            list_sessions,
            pick_audio_file,
            pick_output_dir,
            check_demucs,
            env_status,
            env_install,
            run_demucs,
            read_audio_file,
            get_audio_info,
            read_text_file,
            analyze_structure,
            analyze_chords,
            write_text_file,
            yt_dlp_version,
            update_yt_dlp,
            download_youtube,
            delete_session,
            audio_init,
            audio_load,
            audio_play,
            audio_pause,
            audio_set_gain,
            audio_set_master,
            audio_status,
            audio_render,
            audio_clear_render,
            audio_cancel_render,
        ])
        .run(tauri::generate_context!())
        .expect("Errore avvio applicazione Tauri");
}
