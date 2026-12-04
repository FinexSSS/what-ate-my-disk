//! Sorts the space on a drive into plain categories such as "Apps", "Games" and "Photos".

use crate::scan::{FLAG_LINK, NO_PARENT, ScanTree};
use crate::util::{KnownFolder, known_folder, path_key, system_root};

pub const CATEGORIES: &[(&str, &str)] = &[
    ("windows", "Windows"),
    ("old_windows", "Previous Windows version"),
    ("apps", "Apps"),
    ("games", "Games"),
    ("app_data", "App data and caches"),
    ("downloads", "Downloads"),
    ("pictures", "Photos and pictures"),
    ("videos", "Videos"),
    ("music", "Music"),
    ("documents", "Documents and desktop"),
    ("cloud", "Cloud folders (OneDrive and others)"),
    ("recycle", "Recycle Bin"),
    ("other", "Other files"),
];

pub fn category_label(id: &str) -> &'static str {
    CATEGORIES.iter().find(|c| c.0 == id).map_or("Other files", |c| c.1)
}

enum Class {
    Is(&'static str),
    Deeper,
}

struct Classifier {
    windows_name: String,
    personal: Vec<(String, &'static str)>,
    is_system_drive: bool,
}

impl Classifier {
    fn new(root: &str) -> Self {
        let sys = system_root();
        let windows_name = sys.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_else(|| "windows".into());
        let is_system_drive = path_key(&sys.to_string_lossy()).starts_with(&path_key(root));
        let personal = [
            (KnownFolder::Downloads, "downloads"),
            (KnownFolder::Pictures, "pictures"),
            (KnownFolder::Videos, "videos"),
            (KnownFolder::Music, "music"),
            (KnownFolder::Documents, "documents"),
            (KnownFolder::Desktop, "documents"),
        ]
        .into_iter()
        .filter_map(|(k, c)| known_folder(k).map(|p| (path_key(&p.to_string_lossy()), c)))
        .collect();
        Classifier { windows_name, personal, is_system_drive }
    }

    fn classify(&self, key: &str, segs: &[&str]) -> Class {
        if let Some((_, c)) = self.personal.iter().find(|(p, _)| key == p) {
            return Class::Is(c);
        }
        if self.personal.iter().any(|(p, _)| p.starts_with(key) && p.len() > key.len()) && segs.first() != Some(&"users") {
            // A moved personal folder lives somewhere below; look deeper.
            return Class::Deeper;
        }
        let s0 = segs[0];
        if self.is_system_drive && s0 == self.windows_name {
            return Class::Is("windows");
        }
        match s0 {
            "windows.old" | "$windows.~bt" | "$windows.~ws" | "$winreagent" => return Class::Is("old_windows"),
            "$recycle.bin" => return Class::Is("recycle"),
            "xboxgames" | "steamlibrary" | "riot games" | "games" => return Class::Is("games"),
            "programdata" => return Class::Is("apps"),
            "program files" | "program files (x86)" => {
                return match segs.get(1) {
                    None => Class::Deeper,
                    Some(&"steam") => match segs.get(2) {
                        None => Class::Deeper,
                        Some(&"steamapps") => Class::Is("games"),
                        Some(_) => Class::Is("apps"),
                    },
                    Some(&("epic games" | "riot games" | "ea games" | "ubisoft" | "gog galaxy" | "windowsapps")) => {
                        // Store games install to WindowsApps too, but most of it is apps.
                        if segs[1] == "windowsapps" { Class::Is("apps") } else { Class::Is("games") }
                    }
                    Some(_) => Class::Is("apps"),
                };
            }
            "users" => {
                let Some(_user) = segs.get(1) else { return Class::Deeper };
                return match segs.get(2) {
                    None => Class::Deeper,
                    Some(&"appdata") => match (segs.get(3), segs.get(4)) {
                        (None, _) | (Some(&"local"), None) => Class::Deeper,
                        (Some(&"local"), Some(&"programs")) => Class::Is("apps"),
                        _ => Class::Is("app_data"),
                    },
                    Some(&"downloads") => Class::Is("downloads"),
                    Some(&"pictures") => Class::Is("pictures"),
                    Some(&"videos") => Class::Is("videos"),
                    Some(&"music") => Class::Is("music"),
                    Some(&("documents" | "desktop")) => Class::Is("documents"),
                    Some(n) if n.starts_with("onedrive") || *n == "dropbox" || *n == "google drive" || *n == "icloud drive" => {
                        Class::Is("cloud")
                    }
                    Some(_) => Class::Is("other"),
                };
            }
            _ => {}
        }
        if segs.iter().any(|s| *s == "steamapps") {
            return Class::Is("games");
        }
        if segs.len() == 1 && (s0 == "steam" || s0 == "epic games") {
            return Class::Deeper;
        }
        Class::Is("other")
    }
}

/// Space per category for a scan, largest first.
pub fn category_totals(tree: &ScanTree) -> Vec<(&'static str, u64)> {
    let mut totals: Vec<(&'static str, u64)> = CATEGORIES.iter().map(|c| (c.0, 0)).collect();
    let add = |totals: &mut Vec<(&'static str, u64)>, cat: &str, v: u64| {
        if let Some(t) = totals.iter_mut().find(|t| t.0 == cat) {
            t.1 += v;
        }
    };
    let Some(root) = tree.nodes.first() else { return Vec::new() };
    let classifier = Classifier::new(&tree.root);
    // Files right in the drive root are hiberfil.sys, pagefile.sys and swapfile.sys on the system drive.
    let root_cat = if classifier.is_system_drive { "windows" } else { "other" };
    add(&mut totals, root_cat, root.own_alloc);
    add(&mut totals, "other", root.folded_alloc);
    let root_key = path_key(&tree.root);
    let mut stack: Vec<(u32, String)> = root.children.iter().map(|&c| (c, tree.nodes[c as usize].name.to_lowercase())).collect();
    while let Some((id, rel)) = stack.pop() {
        let n = &tree.nodes[id as usize];
        if n.flags & FLAG_LINK != 0 || n.parent == NO_PARENT {
            continue;
        }
        let key = if root_key.ends_with('\\') { format!("{root_key}{rel}") } else { format!("{root_key}\\{rel}") };
        let segs: Vec<&str> = rel.split('\\').collect();
        match classifier.classify(&key, &segs) {
            Class::Is(c) => add(&mut totals, c, n.alloc),
            Class::Deeper => {
                add(&mut totals, "other", n.own_alloc + n.folded_alloc);
                for &c in &n.children {
                    stack.push((c, format!("{rel}\\{}", tree.nodes[c as usize].name.to_lowercase())));
                }
            }
        }
    }
    totals.retain(|t| t.1 > 0);
    totals.sort_by(|a, b| b.1.cmp(&a.1));
    totals
}
