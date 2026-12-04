// The window app. The same program also runs the background agent (`--agent`, no web view) and
// the elevated helper (`--helper <verb>`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--helper") => std::process::exit(wamd_agent::helper_main(&args)),
        Some("--agent" | "--background") => wamd_agent::run_agent(&args),
        _ => commands::run(&args),
    }
}
