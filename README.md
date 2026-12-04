# What Ate My Disk

A free Windows 10/11 app that shows what is filling your drives, in plain words, and frees space
safely. It is meant to be easy for anyone, including people who are not comfortable with computers.

## What it does

- **Checks every drive.** It lists every folder, biggest first, without opening any file. Links are
  not followed, files that live only in OneDrive or other cloud folders are never downloaded, and
  hard links inside Windows are counted once.
- **Remembers and compares.** A small history of folder sizes lets it say what grew between two
  checks: "Windows Update downloads +1.6 GB", "Steam game: … +40 GB", "a log file grew by 12 GB".
- **Watches quietly (optional).** Once a day, when the PC is idle and on mains power, it checks
  again at low priority. At most one calm notification a day: a drive that grew fast, a file growing
  out of control, a nearly full drive, or a steady trend that will fill the drive soon.
- **Desktop widget (optional).** A small card with a bar per drive and the change since yesterday.
- **Makes space safely**, with only what this PC actually has:
  - *Safe to clean*: app, browser and Windows caches that rebuild themselves (99 rules borrowed
    from MangoDisk; each shows up only when that app's folders exist).
  - *Look before you clean*: the Recycle Bin, old installers and archives in Downloads, big files
    not changed in six months, project build folders (`node_modules`, Rust `target`), download
    caches. Nothing here is ticked for you.
  - *Space Windows keeps out of sight*: hibernation file, previous Windows version, update
    leftovers, crash reports, old drivers. These are cleaned only with Microsoft's own tools
    (Disk Cleanup, DISM, powercfg), after Windows asks for permission and after a restore point
    when possible. Things that must never be touched by hand (WinSxS, the Installer cache, the page
    file) are explained instead.
  - *Duplicate files* in your personal folders, keeping at least one copy of each.
  - *Extras you may not need*: preinstalled Store apps such as News or Solitaire, which can be
    reinstalled from the Store later.

## How it keeps you safe

- Nothing is removed until you choose it and confirm. Personal files go to the Recycle Bin.
- Caches are deleted only inside checked folders under your app data, temporary or home folder.
  Each file is opened without following links, its real location is checked again from the open
  file, and it is deleted through that same handle.
- Windows' folder, Program Files, your personal folders and cloud-synced folders are never a cleanup
  target. Read-only, system, linked and cloud-only files are skipped. A cleanup stops if a folder
  holds much more than when it was measured.
- Administrator rights are used only for a fixed list of Windows' own tools, never for deleting
  files, and Windows asks every time.
- No scary warnings, no "problems found" counts, no registry cleaning. Nothing about your PC is sent
  anywhere; the app only asks GitHub for the newest version when you check for updates.
- Every cleanup is logged (History page and `cleanup-log.jsonl`).

## Parts

| Folder | What it is |
|---|---|
| `crates/wamd-core` | Scanner, history database, explanations, forecast, cleanup rules, safe deletion |
| `crates/wamd-agent` | Tray icon, desktop widget, daily check and notifications (plain Win32, no web view) |
| `app` | The window (Tauri 2 + React). The same program runs the agent with `--agent` and the elevated helper with `--helper <verb>` |

Memory: the window closes completely when you close it. What stays running is the agent, which
draws with plain Windows GDI and creates no web view.

## Building

Needs Rust (MSVC), Node.js 22 and Visual Studio Build Tools (C++).

```
cd app
npm ci
npx tauri dev       # run
npx tauri build     # installer in target/release/bundle/nsis
cargo test --workspace
```

## Licence and credits

GPL-3.0-only (see `LICENSE`). The cleanup rules and their descriptions come from
[MangoDisk](https://github.com/harry0703/MangoDisk) (GPL-3.0-only); see `NOTICE.md`.
