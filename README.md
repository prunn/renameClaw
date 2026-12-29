# RenameClaw

![alt text](https://github.com/prunn/renameClaw/blob/main/src-tauri/icons/128x128@2x.png "Logo")

A desktop app that focuses on single file mouse renaming using saved presets, with a dark/light UI and OS level theme base accent. 

![alt text](https://github.com/prunn/renameClaw/blob/main/screenshot_1.png "Screenshot")

Rust backend (Tauri v2) with a plain HTML/CSS/JS front end in `ui/`. No bundler or npm needed.

## Run
```sh
cargo install tauri-cli --version "^2"
cd renameclaw
cargo tauri icon path/to/any-square.png   # generates src-tauri/icons (one-time)
cargo tauri dev                           # drag files onto the window
# or build once and run the binary directly:
cargo run --manifest-path src-tauri/Cargo.toml
```
Linux needs the WebKitGTK dev packages (see the Tauri v2 prerequisites page).

## Layout
- `src-tauri/src/main.rs`: commands `initial_files`, `existing` (does a target already exist?), `rename_files` (validated, all-or-nothing) and `undo` (batch history in memory).
- `ui/index.html`: the redesigned UI. Presets live in localStorage.

## Windows
Install Rust (MSVC toolchain) and the Visual Studio Build Tools "Desktop development with C++" workload. WebView2 ships with Windows 10/11. Then run the same commands as above. Name checks reject `< > : " | ? * / \\`, trailing dots or spaces, and reserved names such as `CON` or `NUL` on every platform.

## Context menu integration
Settings (gear) has a switch for the file manager menu. It writes `settings.json` (presets and the switch) to the config folder (`%APPDATA%\dev.renameclaw.app` on Windows, `~/.config/dev.renameclaw.app` on Linux) and then:
- **Windows:** creates `HKCU\Software\Classes\*\shell\RenameClaw` with Rename and one entry per preset. Turning the switch off deletes the key.
- **Linux (Nautilus):** creates executable scripts in `~/.local/share/nautilus/scripts/RenameClaw/`. They appear under right-click > Scripts. If Nautilus does not show them yet, run `nautilus -q` once.

Entries run `renameclaw <files> -p=N -q`, which applies preset N headlessly and exits. Errors go to `renameclaw.log` in the config folder (and `notify-send` on Linux). The entries point at the current executable, so toggle the switch off and on again after moving or rebuilding the app.

## Atlas file manager
Linux only: on Windows the switch is hidden, because Atlas already shows the Explorer (registry) entries in its own menu.

The settings popup also has an "Atlas context menu" switch ([Atlas](https://github.com/neondeex/atlas-filemanager), extension format: docs/extensions.md). It writes a declarative `extension.toml` (one command to open the app plus one per preset, each running `renameclaw {input} -p=N -q`) to `<Atlas data folder>/extensions/renameclaw/`. The Atlas docs only say "user data directory", so the app looks in a few likely places (`%APPDATA%\Atlas`, `%LOCALAPPDATA%\Atlas` on Windows, `~/.local/share/atlas` and `~/.config/atlas` on Linux). If none exists, the switch stays off and a field lets you enter the folder yourself. Restart Atlas or reload its extensions afterwards.

## Language
Settings has a Language option at the top: System (default, follows the OS language), English or Français. It translates the whole interface and the context menu entries. Backend messages for failed renames are translated for the common cases. To add a language, extend the `FR` table in `ui/index.html` (English text is the key) and add the language to the selector.
