//! The only things done with administrator rights, each through Windows' own official tool:
//! Disk Cleanup handlers, DISM component cleanup, hibernation settings, and a restore point first.
//!
//! The helper is `wamd-agent.exe --helper <verb>`. It accepts only the fixed verbs below, never a
//! file path, and Windows asks the user to allow it every time.

use std::process::Command;

use crate::reg::{HKEY_LOCAL_MACHINE, Key, delete_value, set_dword};

/// Disk Cleanup handlers the app may run, by their registry key name. The Downloads handler is
/// deliberately absent.
pub const CLEANMGR_HANDLERS: &[(&str, &str)] = &[
    ("Update Cleanup", "Windows Update leftovers"),
    ("Delivery Optimization Files", "Delivery Optimization files"),
    ("Previous Installations", "Previous Windows installation"),
    ("Temporary Setup Files", "Windows setup temporary files"),
    ("Windows Upgrade Log Files", "Windows upgrade logs"),
    ("Windows Error Reporting Files", "Windows error reports"),
    ("System error memory dump files", "System crash dump"),
    ("System error minidump files", "Small crash dumps"),
    ("Temporary Files", "Windows temporary files"),
    ("Device Driver Packages", "Old device driver packages"),
];

const VOLUME_CACHES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches";
const SAGE: u32 = 777;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verb {
    /// Indexes into [`CLEANMGR_HANDLERS`].
    Cleanmgr(Vec<usize>),
    DismComponentCleanup,
    HibernateReduced,
    HibernateOff,
    HibernateOn,
}

impl Verb {
    pub fn parse(s: &str) -> Option<Verb> {
        Some(match s {
            "dism-cleanup" => Verb::DismComponentCleanup,
            "hibernate-reduced" => Verb::HibernateReduced,
            "hibernate-off" => Verb::HibernateOff,
            "hibernate-on" => Verb::HibernateOn,
            _ => {
                let list = s.strip_prefix("cleanmgr:")?;
                let mut idx: Vec<usize> = list.split(',').map(|x| x.parse().ok()).collect::<Option<_>>()?;
                idx.sort_unstable();
                idx.dedup();
                if idx.is_empty() || idx.iter().any(|&i| i >= CLEANMGR_HANDLERS.len()) {
                    return None;
                }
                Verb::Cleanmgr(idx)
            }
        })
    }

    pub fn as_arg(&self) -> String {
        match self {
            Verb::Cleanmgr(idx) => format!("cleanmgr:{}", idx.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")),
            Verb::DismComponentCleanup => "dism-cleanup".into(),
            Verb::HibernateReduced => "hibernate-reduced".into(),
            Verb::HibernateOff => "hibernate-off".into(),
            Verb::HibernateOn => "hibernate-on".into(),
        }
    }

    /// Cleanmgr verb for handler key names (unknown names are ignored).
    pub fn cleanmgr(names: &[&str]) -> Option<Verb> {
        let idx: Vec<usize> =
            names.iter().filter_map(|n| CLEANMGR_HANDLERS.iter().position(|(k, _)| k == n)).collect();
        if idx.is_empty() { None } else { Some(Verb::Cleanmgr(idx)) }
    }
}

/// Exit codes of the helper.
pub const EXIT_OK: i32 = 0;
pub const EXIT_OK_NO_RESTORE_POINT: i32 = 10;
pub const EXIT_FAILED: i32 = 20;
pub const EXIT_BAD_VERB: i32 = 30;
pub const EXIT_NOT_ELEVATED: i32 = 40;

fn system_tool(name: &str) -> std::path::PathBuf {
    crate::util::system_root().join("System32").join(name)
}

fn run_hidden(cmd: &mut Command) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW).status().is_ok_and(|s| s.success())
}

/// Creates a restore point. Fails when System Protection is off or one was made in the last day.
fn restore_point() -> bool {
    let ps = system_tool(r"WindowsPowerShell\v1.0\powershell.exe");
    run_hidden(Command::new(ps).args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Checkpoint-Computer -Description 'Before What Ate My Disk cleanup' -RestorePointType MODIFY_SETTINGS -ErrorAction Stop",
    ]))
}

/// Runs a verb. Called inside the elevated helper process.
pub fn run(verb: &Verb) -> i32 {
    if !crate::util::is_elevated() {
        return EXIT_NOT_ELEVATED;
    }
    let made_restore_point = match verb {
        Verb::HibernateOn => true,
        _ => restore_point(),
    };
    let ok = match verb {
        Verb::Cleanmgr(idx) => run_cleanmgr(idx),
        Verb::DismComponentCleanup => {
            run_hidden(Command::new(system_tool("Dism.exe")).args(["/Online", "/Cleanup-Image", "/StartComponentCleanup"]))
        }
        Verb::HibernateReduced => run_hidden(Command::new(system_tool("powercfg.exe")).args(["/hibernate", "/type", "reduced"])),
        Verb::HibernateOff => run_hidden(Command::new(system_tool("powercfg.exe")).args(["/hibernate", "off"])),
        Verb::HibernateOn => run_hidden(Command::new(system_tool("powercfg.exe")).args(["/hibernate", "on"])),
    };
    match (ok, made_restore_point) {
        (false, _) => EXIT_FAILED,
        (true, true) => EXIT_OK,
        (true, false) => EXIT_OK_NO_RESTORE_POINT,
    }
}

fn run_cleanmgr(idx: &[usize]) -> bool {
    let flag = format!("StateFlags{SAGE:04}");
    let Some(root) = Key::open(HKEY_LOCAL_MACHINE, VOLUME_CACHES) else { return false };
    // Clear our flag everywhere, then set it only on the chosen handlers.
    for sub in root.subkeys() {
        delete_value(HKEY_LOCAL_MACHINE, &format!(r"{VOLUME_CACHES}\{sub}"), &flag);
    }
    let mut any = false;
    for &i in idx {
        let key = format!(r"{VOLUME_CACHES}\{}", CLEANMGR_HANDLERS[i].0);
        any |= set_dword(HKEY_LOCAL_MACHINE, &key, &flag, 2);
    }
    let ok = any && Command::new(system_tool("cleanmgr.exe")).arg(format!("/sagerun:{SAGE}")).status().is_ok_and(|s| s.success());
    for &i in idx {
        delete_value(HKEY_LOCAL_MACHINE, &format!(r"{VOLUME_CACHES}\{}", CLEANMGR_HANDLERS[i].0), &flag);
    }
    ok
}

/// Starts the helper with administrator rights and waits for it. Windows shows its permission
/// prompt; Err(message) when the user said no or it could not start.
pub fn launch_elevated(agent: &std::path::Path, verb: &Verb) -> Result<i32, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let file = crate::util::wide(agent);
    let verb_w = crate::util::wide("runas");
    let params = crate::util::wide(format!("--helper {}", verb.as_arg()));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb_w.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: all strings outlive the call; the process handle is closed below.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let err = unsafe { GetLastError() };
        return Err(if err == 1223 {
            "You chose not to allow it, so nothing changed.".into()
        } else {
            format!("Windows could not start the helper (error {err}).")
        });
    }
    if info.hProcess.is_null() {
        return Err("The helper did not start.".into());
    }
    let mut code = 0u32;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    Ok(code as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbs_round_trip_and_reject_anything_else() {
        let v = Verb::cleanmgr(&["Update Cleanup", "Previous Installations"]).unwrap();
        assert_eq!(Verb::parse(&v.as_arg()), Some(v));
        assert_eq!(Verb::parse("hibernate-off"), Some(Verb::HibernateOff));
        assert_eq!(Verb::parse("cleanmgr:99"), None);
        assert_eq!(Verb::parse("cleanmgr:"), None);
        assert_eq!(Verb::parse(r"C:\Windows"), None);
        assert_eq!(Verb::parse("cleanmgr:0;del"), None);
        assert!(Verb::cleanmgr(&["Downloads Folder"]).is_none());
    }
}
