//! Minimal registry access.

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::*;

use crate::util::{from_wide, wide};

/// A registry hive. A safe stand-in for raw HKEY values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
}

pub const HKEY_CURRENT_USER: Hive = Hive::CurrentUser;
pub const HKEY_LOCAL_MACHINE: Hive = Hive::LocalMachine;

impl Hive {
    fn raw(self) -> HKEY {
        match self {
            Hive::CurrentUser => windows_sys::Win32::System::Registry::HKEY_CURRENT_USER,
            Hive::LocalMachine => windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        }
    }
}

pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened by RegOpenKeyExW and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    pub fn open(root: Hive, path: &str) -> Option<Key> {
        Self::open_raw(root.raw(), path, KEY_READ)
    }

    /// Opens the 32-bit view (WOW6432Node) of a machine key.
    pub fn open_32(root: Hive, path: &str) -> Option<Key> {
        Self::open_raw(root.raw(), path, KEY_READ | KEY_WOW64_32KEY)
    }

    pub fn open_with(root: Hive, path: &str, access: REG_SAM_FLAGS) -> Option<Key> {
        Self::open_raw(root.raw(), path, access)
    }

    fn open_raw(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> Option<Key> {
        let w = wide(path);
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY: NUL-terminated path; the key is closed by Drop.
        let rc = unsafe { RegOpenKeyExW(root, w.as_ptr(), 0, access, &mut h) };
        (rc == ERROR_SUCCESS).then_some(Key(h))
    }

    /// Opens a subkey of this key for reading.
    pub fn open_sub(&self, sub: &str) -> Option<Key> {
        Self::open_raw(self.0, sub, KEY_READ)
    }

    pub fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u16; 512];
        for i in 0.. {
            let mut len = buf.len() as u32;
            // SAFETY: buffer length passed in characters.
            let rc = unsafe {
                RegEnumKeyExW(self.0, i, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
            };
            if rc != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[..len as usize]));
        }
        out
    }

    fn raw(&self, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let w = wide(name);
        let mut kind: REG_VALUE_TYPE = 0;
        let mut len = 0u32;
        // SAFETY: first call asks for the size only.
        let rc = unsafe { RegQueryValueExW(self.0, w.as_ptr(), std::ptr::null(), &mut kind, std::ptr::null_mut(), &mut len) };
        if rc != ERROR_SUCCESS || len > 1 << 20 {
            return None;
        }
        let mut data = vec![0u8; len as usize + 2];
        let mut len2 = len;
        let rc = unsafe { RegQueryValueExW(self.0, w.as_ptr(), std::ptr::null(), &mut kind, data.as_mut_ptr(), &mut len2) };
        if rc != ERROR_SUCCESS {
            return None;
        }
        data.truncate(len2 as usize);
        Some((kind, data))
    }

    pub fn string(&self, name: &str) -> Option<String> {
        let (kind, data) = self.raw(name)?;
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return None;
        }
        let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let s = from_wide(&units);
        Some(if kind == REG_EXPAND_SZ { expand_env(&s) } else { s })
    }

    pub fn dword(&self, name: &str) -> Option<u32> {
        let (kind, data) = self.raw(name)?;
        (kind == REG_DWORD && data.len() >= 4).then(|| u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
    }
}

/// Writes a string value (the key must exist and be writable).
pub fn set_string(root: Hive, path: &str, name: &str, value: &str) -> bool {
    let Some(k) = Key::open_with(root, path, KEY_SET_VALUE) else { return false };
    let n = wide(name);
    let v = wide(value);
    // SAFETY: data length in bytes including the terminating NUL.
    unsafe { RegSetValueExW(k.0, n.as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32) == ERROR_SUCCESS }
}

pub fn set_dword(root: Hive, path: &str, name: &str, value: u32) -> bool {
    let Some(k) = Key::open_with(root, path, KEY_SET_VALUE | KEY_WOW64_64KEY) else { return false };
    let n = wide(name);
    let v = value.to_le_bytes();
    // SAFETY: four bytes of DWORD data.
    unsafe { RegSetValueExW(k.0, n.as_ptr(), 0, REG_DWORD, v.as_ptr(), 4) == ERROR_SUCCESS }
}

pub fn delete_value(root: Hive, path: &str, name: &str) -> bool {
    let Some(k) = Key::open_with(root, path, KEY_SET_VALUE | KEY_WOW64_64KEY) else { return false };
    let n = wide(name);
    // SAFETY: NUL-terminated value name.
    unsafe { RegDeleteValueW(k.0, n.as_ptr()) == ERROR_SUCCESS }
}

pub fn expand_env(s: &str) -> String {
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    let src = wide(s);
    let mut buf = vec![0u16; 1024];
    // SAFETY: buffer length passed in characters.
    let n = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n > buf.len() {
        return s.to_string();
    }
    from_wide(&buf[..n])
}

/// Creates (or opens) a key and writes string values into it; an empty name is the default value.
pub fn create_with_strings(root: Hive, path: &str, values: &[(&str, &str)]) -> bool {
    let w = wide(path);
    let mut h: HKEY = std::ptr::null_mut();
    // SAFETY: NUL-terminated path; the key is closed by Key's Drop.
    let rc = unsafe {
        RegCreateKeyExW(root.raw(), w.as_ptr(), 0, std::ptr::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, std::ptr::null(), &mut h, std::ptr::null_mut())
    };
    if rc != ERROR_SUCCESS {
        return false;
    }
    let key = Key(h);
    values.iter().all(|(name, value)| {
        let n = wide(name);
        let v = wide(value);
        let name_ptr = if name.is_empty() { std::ptr::null() } else { n.as_ptr() };
        // SAFETY: data length in bytes including the terminating NUL.
        unsafe { RegSetValueExW(key.0, name_ptr, 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32) == ERROR_SUCCESS }
    })
}

/// Deletes a key and everything under it.
pub fn delete_tree(root: Hive, path: &str) {
    let w = wide(path);
    // SAFETY: NUL-terminated path.
    unsafe { RegDeleteTreeW(root.raw(), w.as_ptr()) };
}
