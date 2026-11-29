//! Real registry over `winreg`.
use crate::registry::{Hive, KeyPath, RegData, Registry};
use std::io::ErrorKind;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

pub struct WinRegistry;

fn split(k: &KeyPath) -> (RegKey, String) {
    let p = k.path.trim_matches('\\');
    match &k.hive {
        Hive::Hklm => (RegKey::predef(HKEY_LOCAL_MACHINE), p.to_string()),
        Hive::Hku(n) => (
            RegKey::predef(HKEY_USERS),
            if p.is_empty() { n.clone() } else { format!("{n}\\{p}") },
        ),
    }
}

fn open(k: &KeyPath, flags: u32) -> std::io::Result<Option<RegKey>> {
    let (root, p) = split(k);
    match root.open_subkey_with_flags(&p, flags) {
        Ok(key) => Ok(Some(key)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(|u| u.to_le_bytes())
        .collect()
}

fn from_utf16(bytes: &[u8]) -> String {
    let u: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = u.iter().position(|&c| c == 0).unwrap_or(u.len());
    String::from_utf16_lossy(&u[..end])
}

pub fn to_raw(d: &RegData) -> RegValue {
    match d {
        RegData::Dword(v) => RegValue {
            bytes: v.to_le_bytes().to_vec(),
            vtype: REG_DWORD,
        },
        RegData::Qword(v) => RegValue {
            bytes: v.to_le_bytes().to_vec(),
            vtype: REG_QWORD,
        },
        RegData::Sz(s) => RegValue {
            bytes: utf16z(s),
            vtype: REG_SZ,
        },
        RegData::ExpandSz(s) => RegValue {
            bytes: utf16z(s),
            vtype: REG_EXPAND_SZ,
        },
        RegData::MultiSz(v) => {
            let mut b: Vec<u8> = v.iter().flat_map(|s| utf16z(s)).collect();
            b.extend_from_slice(&[0, 0]);
            RegValue {
                bytes: b,
                vtype: REG_MULTI_SZ,
            }
        }
        RegData::Binary(b) => RegValue {
            bytes: b.clone(),
            vtype: REG_BINARY,
        },
    }
}

pub fn from_raw(v: &RegValue) -> Option<RegData> {
    Some(match v.vtype {
        REG_DWORD if v.bytes.len() >= 4 => RegData::Dword(u32::from_le_bytes(v.bytes[..4].try_into().ok()?)),
        REG_QWORD if v.bytes.len() >= 8 => RegData::Qword(u64::from_le_bytes(v.bytes[..8].try_into().ok()?)),
        REG_SZ => RegData::Sz(from_utf16(&v.bytes)),
        REG_EXPAND_SZ => RegData::ExpandSz(from_utf16(&v.bytes)),
        REG_MULTI_SZ => {
            let u: Vec<u16> = v
                .bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            RegData::MultiSz(
                u.split(|&c| c == 0)
                    .filter(|s| !s.is_empty())
                    .map(String::from_utf16_lossy)
                    .collect(),
            )
        }
        REG_BINARY => RegData::Binary(v.bytes.clone()),
        _ => return None,
    })
}

impl Registry for WinRegistry {
    fn get(&self, k: &KeyPath, name: &str) -> anyhow::Result<Option<RegData>> {
        let Some(key) = open(k, KEY_READ)? else { return Ok(None) };
        match key.get_raw_value(name) {
            Ok(v) => Ok(from_raw(&v)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn set(&self, k: &KeyPath, name: &str, d: &RegData) -> anyhow::Result<()> {
        let (root, p) = split(k);
        // Read and write only: full access also asks for the right to change the key's permissions
        // and owner, which Windows refuses on keys whose ACL allows writing values but nothing more.
        let (key, _) = root.create_subkey_with_flags(&p, KEY_READ | KEY_WRITE)?;
        key.set_raw_value(name, &to_raw(d))?;
        Ok(())
    }

    fn delete_value(&self, k: &KeyPath, name: &str) -> anyhow::Result<()> {
        let Some(key) = open(k, KEY_READ | KEY_WRITE)? else {
            return Ok(());
        };
        match key.delete_value(name) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn key_exists(&self, k: &KeyPath) -> anyhow::Result<bool> {
        Ok(open(k, KEY_READ)?.is_some())
    }

    fn delete_tree(&self, k: &KeyPath) -> anyhow::Result<()> {
        let (root, p) = split(k);
        if p.is_empty() {
            anyhow::bail!("refusing to delete a hive root");
        }
        match root.delete_subkey_all(&p) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn delete_key_if_empty(&self, k: &KeyPath) -> anyhow::Result<()> {
        let Some(key) = open(k, KEY_READ)? else { return Ok(()) };
        let info = key.query_info()?;
        drop(key);
        if info.values != 0 || info.sub_keys != 0 {
            return Ok(());
        }
        let (root, p) = split(k);
        if p.is_empty() {
            anyhow::bail!("refusing to delete a hive root");
        }
        // Non-recursive delete: Windows refuses if a subkey appeared in the meantime.
        match root.delete_subkey(&p) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn subkeys(&self, k: &KeyPath) -> anyhow::Result<Vec<String>> {
        let Some(key) = open(k, KEY_READ)? else { return Ok(vec![]) };
        Ok(key.enum_keys().filter_map(Result::ok).collect())
    }

    fn values(&self, k: &KeyPath) -> anyhow::Result<Vec<(String, RegData)>> {
        let Some(key) = open(k, KEY_READ)? else { return Ok(vec![]) };
        Ok(key
            .enum_values()
            .filter_map(Result::ok)
            .filter_map(|(n, v)| from_raw(&v).map(|d| (n, d)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_roundtrip_all_types() {
        for d in [
            RegData::Dword(7),
            RegData::Qword(1 << 40),
            RegData::Sz("مرحبا".into()),
            RegData::ExpandSz("%SystemRoot%".into()),
            RegData::MultiSz(vec!["en-US".into(), "ar-SA".into()]),
            RegData::Binary(vec![0, 0, 0, 0, 0x38, 0, 0x38, 0xE0]),
        ] {
            assert_eq!(from_raw(&to_raw(&d)), Some(d));
        }
    }

    #[test]
    #[ignore]
    fn real_registry_roundtrip() {
        let sid = crate::sys::current_sid().unwrap();
        let r = WinRegistry;
        let k = KeyPath::hku(sid, "Software\\3zClickTest");
        r.set(&k, "v", &RegData::Sz("x".into())).unwrap();
        assert_eq!(r.get(&k, "v").unwrap(), Some(RegData::Sz("x".into())));
        r.delete_tree(&k).unwrap();
        assert!(!r.key_exists(&k).unwrap());
    }

    #[test]
    #[ignore]
    fn real_delete_key_if_empty() {
        let sid = crate::sys::current_sid().unwrap();
        let r = WinRegistry;
        let parent = KeyPath::hku(sid.clone(), "Software\\3zClickTest2");
        let child = KeyPath::hku(sid, "Software\\3zClickTest2\\C");
        r.set(&child, "v", &RegData::Dword(1)).unwrap();
        r.delete_key_if_empty(&parent).unwrap();
        r.delete_key_if_empty(&child).unwrap();
        assert!(r.key_exists(&child).unwrap());
        r.delete_value(&child, "v").unwrap();
        r.delete_key_if_empty(&child).unwrap();
        assert!(!r.key_exists(&child).unwrap());
        r.delete_key_if_empty(&parent).unwrap();
        assert!(!r.key_exists(&parent).unwrap());
    }
}
