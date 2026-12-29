#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    env, fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::State;

type Pair = (String, String);

/// Undo history: each entry is one batch of (old_path, new_path) renames.
#[derive(Default)]
struct History(Mutex<Vec<Vec<Pair>>>);

#[derive(Deserialize)]
struct Rename {
    from: String, // full path of the existing file
    to: String,   // new file name only (no directory)
}

/// One saved preset. Mirrors the option fields of the UI.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Preset {
    title: String,
    method: String, // find | remove | case | prefix | suffix | regex
    find: String,
    repl: String,
    chars: String,
    mode: String, // lower | upper | title | camel
    prefix: String,
    suffix: String,
    pattern: String,
}

/// Stored in settings.json inside the config folder, so the command line can read presets too.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Settings {
    presets: Vec<Preset>,
    explorer: bool, // file manager integration (Explorer on Windows, Nautilus on Linux)
    atlas: bool,    // Atlas file manager extension
    atlas_path: String, // optional override of Atlas's data folder
    lang: String,   // "fr" or "en": language of the menu entries
}

// -------------------------------------------------------------- clipboard

/// The web view's own clipboard API is blocked in WebKitGTK (Linux), so the backend reads it.
#[tauri::command]
fn read_clipboard() -> Result<String, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    clipboard.get_text().map_err(|e| e.to_string())
}

// ------------------------------------------------------------ media tags

#[derive(Serialize, Default)]
struct Meta {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    year: Option<u32>,
    track: Option<u32>,
    genre: Option<String>,
    duration: Option<u64>, // seconds
}

/// Read-only tags (ID3, MP4, Vorbis, ...) for the preview pane. None when the format is not supported.
#[tauri::command]
async fn read_meta(path: String) -> Option<Meta> {
    use lofty::prelude::*;
    let tagged = lofty::read_from_path(&path).ok()?;
    let mut m = Meta { duration: Some(tagged.properties().duration().as_secs()), ..Default::default() };
    if let Some(t) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
        m.title = t.title().map(|s| s.into_owned());
        m.artist = t.artist().map(|s| s.into_owned());
        m.album = t.album().map(|s| s.into_owned());
        m.genre = t.genre().map(|s| s.into_owned());
        m.year = t.year();
        m.track = t.track();
    }
    Some(m)
}

// ---------------------------------------------------------------- about

#[derive(Serialize)]
struct About {
    name: String,
    version: String,
    authors: String,
}

/// Name, version and author(s) come from Cargo.toml (`version` and `authors`).
#[tauri::command]
fn about() -> About {
    About {
        name: "RenameClaw".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        authors: env!("CARGO_PKG_AUTHORS").replace(':', ", "),
    }
}

// ---------------------------------------------------------------- config

fn config_dir() -> PathBuf {
    let base = if cfg!(windows) {
        env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(|| PathBuf::from(".")).join("dev.rustrename.app")
}

fn read_settings() -> Settings {
    fs::read_to_string(config_dir().join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

#[tauri::command]
fn load_settings() -> Settings {
    read_settings()
}

/// Saves settings, then (re)creates or removes the file manager menu entries to match.
#[tauri::command]
fn save_settings(settings: Settings) -> Result<(), String> {
    let dir = config_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    fs::write(dir.join("settings.json"), json).map_err(|e| e.to_string())?;
    integrate_all(&settings)
}

/// Picks the French or English text for menu entries.
fn tr(s: &Settings, en: &'static str, fr: &'static str) -> &'static str {
    if s.lang == "fr" { fr } else { en }
}

fn label(p: &Preset, i: usize) -> String {
    if p.title.trim().is_empty() { format!("Preset {}", i + 1) } else { p.title.clone() }
}

// ------------------------------------------------- file manager integration

/// Windows: HKCU\Software\Classes\*\shell\RenameClaw (a submenu when presets exist).
#[cfg(windows)]
fn integrate_os(s: &Settings, exe: &Path) -> io::Result<()> {
    use winreg::{enums::*, RegKey};
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (shell, _) = hkcu.create_subkey("Software\\Classes\\*\\shell")?;
    let _ = shell.delete_subkey_all("RenameClaw"); // always start clean
    let _ = shell.delete_subkey_all("RustRename"); // leftover from the old app name
    if !s.explorer {
        return Ok(());
    }
    let exe = exe.display().to_string();
    let open = format!("\"{exe}\" \"%1\"");
    let (menu, _) = shell.create_subkey("RenameClaw")?;
    menu.set_value("Icon", &exe)?;
    if s.presets.is_empty() {
        menu.set_value("", &tr(s, "Rename with RenameClaw", "Renommer avec RenameClaw"))?;
        menu.create_subkey("command")?.0.set_value("", &open)?;
    } else {
        menu.set_value("MUIVerb", &"RenameClaw")?;
        menu.set_value("SubCommands", &"")?;
        let (sub, _) = menu.create_subkey("shell")?;
        let (item, _) = sub.create_subkey("open")?;
        item.set_value("MUIVerb", &tr(s, "Rename", "Renommer"))?;
        item.set_value("Icon", &exe)?;
        item.create_subkey("command")?.0.set_value("", &open)?;
        for (i, p) in s.presets.iter().enumerate() {
            let (k, _) = sub.create_subkey(format!("preset{i}"))?;
            k.set_value("MUIVerb", &label(p, i))?;
            k.set_value("Icon", &exe)?;
            if i == 0 {
                k.set_value("CommandFlags", &0x20u32)?; // separator before the first preset
            }
            k.create_subkey("command")?.0.set_value("", &format!("\"{exe}\" \"%1\" -p={i} -q"))?;
        }
    }
    Ok(())
}

/// Linux: executable scripts in ~/.local/share/nautilus/scripts/RenameClaw/ (right-click > Scripts).
#[cfg(target_os = "linux")]
const SCRIPT: &str = "#!/bin/bash\nfiles=()\nwhile IFS= read -r f; do [ -n \"$f\" ] && files+=(\"$f\"); done <<< \"$NAUTILUS_SCRIPT_SELECTED_FILE_PATHS\"\nexec {EXE} \"${files[@]}\"{ARGS}\n";

#[cfg(target_os = "linux")]
fn integrate_os(s: &Settings, exe: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = data.join("nautilus/scripts/RenameClaw");
    let old = data.join("nautilus/scripts/RustRename"); // leftover from the old app name
    if old.exists() {
        let _ = fs::remove_dir_all(&old);
    }
    if !s.explorer {
        if dir.exists() {
            fs::remove_dir_all(&dir)?; // only our own folder
        }
        return Ok(());
    }
    // Update in place instead of deleting and recreating the folder, so a file manager that is
    // watching it never sees it empty.
    fs::create_dir_all(&dir)?;
    let mut written: HashSet<String> = HashSet::new();
    let quoted = format!("'{}'", exe.display().to_string().replace('\'', "'\\''"));
    let mut entries: Vec<(String, String)> = vec![(tr(s, "Open RenameClaw", "Ouvrir RenameClaw").to_string(), String::new())];
    for (i, p) in s.presets.iter().enumerate() {
        entries.push((label(p, i), format!(" -p={i} -q")));
    }
    for (title, args) in entries {
        let clean: String = title.chars().map(|c| if c == '/' || c == '\0' { '_' } else { c }).collect();
        let mut base = clean.trim().trim_start_matches('.').to_string();
        if base.is_empty() {
            base = "Preset".into();
        }
        let mut name = base.clone();
        let mut n = 2;
        while written.contains(&name) {
            name = format!("{base} ({n})");
            n += 1;
        }
        let path = dir.join(&name);
        fs::write(&path, SCRIPT.replace("{EXE}", &quoted).replace("{ARGS}", &args))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        written.insert(name);
    }
    // Remove scripts of presets that no longer exist.
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let fname = entry.file_name().to_string_lossy().into_owned();
        if !written.contains(&fname) {
            let p = entry.path();
            if p.is_dir() { fs::remove_dir_all(&p)?; } else { fs::remove_file(&p)?; }
        }
    }
    // Make sure everything really is there; otherwise report it to the UI.
    for n in &written {
        if !dir.join(n).is_file() {
            return Err(io::Error::new(io::ErrorKind::Other, format!("script \"{n}\" was not created")));
        }
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn integrate_os(_s: &Settings, _exe: &Path) -> io::Result<()> {
    Ok(())
}

// ------------------------------------------------------ Atlas file manager

/// Atlas keeps extensions in its user data directory under extensions/<id>/extension.toml
/// (https://github.com/neondeex/atlas-filemanager/blob/main/docs/extensions.md). The docs do not
/// name the folder, so these candidates are best guesses; `atlas_path` in settings overrides them.
fn atlas_dir(s: &Settings) -> Option<PathBuf> {
    let custom = s.atlas_path.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        return p.is_dir().then_some(p);
    }
    let home = env::var_os("HOME").map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for var in ["APPDATA", "LOCALAPPDATA"] {
            if let Some(b) = env::var_os(var) {
                candidates.push(PathBuf::from(b).join("Atlas"));
            }
        }
    } else {
        let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home.clone().map(|h| h.join(".local/share")));
        let conf = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home.clone().map(|h| h.join(".config")));
        for base in [data, conf].into_iter().flatten() {
            candidates.push(base.join("atlas"));
            candidates.push(base.join("Atlas"));
        }
    }
    candidates.into_iter().find(|p| p.is_dir())
}

#[derive(Serialize)]
struct AtlasInfo {
    found: bool,
    path: String, // where the extension is written
}

#[tauri::command]
fn atlas_info(path: String) -> AtlasInfo {
    let s = Settings { atlas_path: path, ..Default::default() };
    match atlas_dir(&s) {
        Some(p) => AtlasInfo { found: true, path: p.join("extensions").join("renameclaw").display().to_string() },
        None => AtlasInfo { found: false, path: String::new() },
    }
}

/// Declarative extension: one command for opening the app plus one per preset.
fn atlas_manifest(s: &Settings, exe: &Path) -> String {
    let q = |v: &str| format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], " "));
    let exe_s = exe.display().to_string();
    let mut out = format!(
        "id = \"renameclaw\"\nname = \"RenameClaw\"\nversion = {}\nauthor = {}\ndescription = \"Rename files with RenameClaw and your presets\"\nkind = \"declarative\"\n",
        q(env!("CARGO_PKG_VERSION")),
        q(&env!("CARGO_PKG_AUTHORS").replace(':', ", "))
    );
    let mut command = |id: &str, title: &str, args: &str| {
        out.push_str(&format!(
            "\n[[commands]]\nid = {}\ntitle = {}\nrequires = [{}]\nper_file = true\naccepts = {{ any = true }}\nrun = {}\n",
            q(id),
            q(title),
            q(&exe_s),
            q(&format!("\"{exe_s}\" {{input}}{args}"))
        ));
    };
    command("open", tr(s, "Rename with RenameClaw", "Renommer avec RenameClaw"), "");
    for (i, p) in s.presets.iter().enumerate() {
        command(&format!("preset-{i}"), &label(p, i), &format!(" -p={i} -q"));
    }
    out
}

fn integrate_atlas(s: &Settings, exe: &Path) -> io::Result<()> {
    // On Windows Atlas already lists the Explorer (registry) entries, so no extension is wanted:
    // treat the option as off, which also removes an extension written by an earlier version.
    if cfg!(windows) && s.atlas {
        let mut off = s.clone();
        off.atlas = false;
        return integrate_atlas(&off, exe);
    }
    let Some(dir) = atlas_dir(s) else {
        return if s.atlas {
            Err(io::Error::new(io::ErrorKind::NotFound, "Atlas data folder not found. Enter it in the field below."))
        } else {
            Ok(())
        };
    };
    let ext_dir = dir.join("extensions").join("renameclaw");
    if !s.atlas {
        if ext_dir.exists() {
            fs::remove_dir_all(&ext_dir)?; // only our own extension folder
        }
        return Ok(());
    }
    fs::create_dir_all(&ext_dir)?;
    fs::write(ext_dir.join("extension.toml"), atlas_manifest(s, exe))
}

/// Updates every file manager integration that is switched on (or off).
fn integrate_all(s: &Settings) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let a = integrate_os(s, &exe).map_err(|e| e.to_string());
    let b = integrate_atlas(s, &exe).map_err(|e| e.to_string());
    a.and(b)
}

// -------------------------------------------------------- rename methods

fn split_ext(n: &str) -> (&str, &str) {
    match n.rfind('.') {
        Some(i) if i > 0 => (&n[..i], &n[i + 1..]),
        _ => (n, ""),
    }
}

fn title_case(s: &str) -> String {
    let mut out = String::new();
    let mut after_sep = true;
    for c in s.to_lowercase().chars() {
        if after_sep && c.is_alphabetic() {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        after_sep = c.is_whitespace() || c == '_' || c == '-';
    }
    out
}

fn camel_case(s: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev = ' ';
    for c in s.chars() {
        if c.is_whitespace() || c == '_' || c == '-' {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
        } else {
            if prev.is_ascii_lowercase() && c.is_ascii_uppercase() && !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
        prev = c;
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let w = w.to_lowercase();
            if i == 0 {
                return w;
            }
            let mut ch = w.chars();
            match ch.next() {
                Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<String>()
}

/// Same behavior as the UI: methods work on the name without its extension.
fn transform(name: &str, p: &Preset) -> String {
    let (stem, ext) = split_ext(name);
    let out: String = match p.method.as_str() {
        "find" if !p.find.is_empty() => stem.replace(&p.find, &p.repl),
        "remove" if !p.chars.is_empty() => stem.chars().filter(|c| !p.chars.contains(*c)).collect::<String>(),
        "case" => match p.mode.as_str() {
            "lower" => stem.to_lowercase(),
            "upper" => stem.to_uppercase(),
            "title" => title_case(stem),
            "camel" => camel_case(stem),
            _ => stem.to_string(),
        },
        "prefix" => format!("{}{}", p.prefix, stem),
        "suffix" => format!("{}{}", stem, p.suffix),
        "regex" if !p.pattern.is_empty() => match Regex::new(&p.pattern) {
            Ok(re) => re.replace_all(stem, "").into_owned(),
            Err(_) => stem.to_string(),
        },
        _ => stem.to_string(),
    };
    if ext.is_empty() { out } else { format!("{out}.{ext}") }
}

// ------------------------------------------------------- renaming on disk

/// Command-line arguments: file paths, `-p=N` (apply preset N and exit) and `-q` (accepted for
/// compatibility with the old Explorer entries; runs without a window anyway).
fn cli() -> (Vec<String>, Option<usize>, bool) {
    let (mut files, mut preset, mut quiet) = (Vec::new(), None, false);
    for a in env::args().skip(1) {
        if let Some(v) = a.strip_prefix("-p=") {
            preset = v.parse().ok();
        } else if a == "-q" {
            quiet = true;
        } else if Path::new(&a).is_file() {
            files.push(a);
        }
    }
    (files, preset, quiet)
}

#[tauri::command]
fn initial_files() -> Vec<String> {
    cli().0
}

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Rejects names that are invalid on Windows, which is a superset of what Linux and macOS refuse.
fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.len() > 255 {
        return Err(format!("Invalid file name: \"{name}\""));
    }
    if name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) {
        return Err(format!("\"{name}\" contains a character that is not allowed"));
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(format!("\"{name}\" cannot end with a space or a dot"));
    }
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) {
        return Err(format!("\"{name}\" is a reserved name on Windows"));
    }
    Ok(())
}

/// For each candidate path, whether something (even a broken symlink) already exists there.
#[tauri::command]
fn existing(paths: Vec<String>) -> Vec<bool> {
    paths.iter().map(|p| fs::symlink_metadata(p).is_ok()).collect()
}

/// All-or-nothing rename. Returns (old_path, new_path) for every file that changed.
fn do_rename(renames: Vec<Rename>) -> Result<Vec<Pair>, String> {
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    for r in &renames {
        let from = PathBuf::from(&r.from);
        let to = from.with_file_name(&r.to);
        if to != from {
            check_name(&r.to)?; // only names that actually change are checked
            plan.push((from, to));
        }
    }

    // Conflict checks: duplicate targets, or a target that already exists.
    let mut seen = HashSet::new();
    for (from, to) in &plan {
        let case_only = from.to_string_lossy().eq_ignore_ascii_case(&to.to_string_lossy());
        if !seen.insert(to.clone()) || (to.exists() && !case_only) {
            return Err(format!("\"{}\" already exists", to.file_name().unwrap_or_default().to_string_lossy()));
        }
    }

    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (from, to) in plan {
        if let Err(e) = fs::rename(&from, &to) {
            for (f, t) in done.iter().rev() {
                let _ = fs::rename(t, f); // roll back
            }
            return Err(e.to_string());
        }
        done.push((from, to));
    }
    Ok(done
        .iter()
        .map(|(f, t)| (f.to_string_lossy().into_owned(), t.to_string_lossy().into_owned()))
        .collect())
}

#[tauri::command]
fn rename_files(renames: Vec<Rename>, history: State<History>) -> Result<Vec<Pair>, String> {
    let pairs = do_rename(renames)?;
    if !pairs.is_empty() {
        history.0.lock().unwrap().push(pairs.clone());
    }
    Ok(pairs)
}

/// Reverts the last batch. Returns (current_path, restored_path) pairs.
#[tauri::command]
fn undo(history: State<History>) -> Result<Vec<Pair>, String> {
    let batch = history.0.lock().unwrap().pop().ok_or("Nothing to undo")?;
    let mut back = Vec::new();
    for (old, new) in batch.iter().rev() {
        fs::rename(new, old).map_err(|e| e.to_string())?;
        back.push((new.clone(), old.clone()));
    }
    Ok(back)
}

// ------------------------------------------------------ headless preset run

/// There is no window in this mode, so errors go to stderr, a log file and (Linux) notify-send.
fn report(msg: &str) {
    use std::io::Write;
    eprintln!("{msg}");
    let _ = fs::create_dir_all(config_dir());
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(config_dir().join("renameclaw.log")) {
        let _ = writeln!(f, "{msg}");
    }
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("notify-send").args(["RenameClaw", msg]).status();
}

fn run_preset(files: &[String], idx: usize) -> Result<usize, String> {
    let settings = read_settings();
    let preset = settings.presets.get(idx).ok_or_else(|| format!("Preset {idx} not found"))?;
    let renames: Vec<Rename> = files
        .iter()
        .filter_map(|f| {
            let name = Path::new(f).file_name()?.to_string_lossy().into_owned();
            Some(Rename { from: f.clone(), to: transform(&name, preset) })
        })
        .collect();
    Ok(do_rename(renames)?.len())
}

fn main() {
    let (files, preset, _quiet) = cli();
    if let Some(idx) = preset {
        match run_preset(&files, idx) {
            Ok(_) => std::process::exit(0),
            Err(e) => {
                report(&e);
                std::process::exit(1);
            }
        }
    }
    // Self-heal: recreate the menu entries on every start (for example after the exe moved).
    let settings = read_settings();
    if settings.explorer || settings.atlas {
        let _ = integrate_all(&settings);
    }
    tauri::Builder::default()
        .manage(History::default())
        .invoke_handler(tauri::generate_handler![
            initial_files,
            existing,
            rename_files,
            undo,
            load_settings,
            save_settings,
            about,
            read_clipboard,
            read_meta,
            atlas_info
        ])
        .run(tauri::generate_context!())
        .expect("error while running RenameClaw");
}
