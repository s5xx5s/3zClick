use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RegData {
    Dword(u32),
    Qword(u64),
    Sz(String),
    ExpandSz(String),
    MultiSz(Vec<String>),
    Binary(Vec<u8>),
}

/// Registry root. `Hku` holds the subkey name directly under HKEY_USERS.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Hive {
    Hklm,
    Hku(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyPath {
    pub hive: Hive,
    pub path: String,
}

/// As regedit shows it, such as `HKLM\SOFTWARE\Policies`.
impl std::fmt::Display for KeyPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.hive {
            Hive::Hklm => write!(f, "HKLM\\{}", self.path),
            Hive::Hku(user) => write!(f, "HKU\\{user}\\{}", self.path),
        }
    }
}

impl KeyPath {
    pub fn new(hive: Hive, path: impl Into<String>) -> Self {
        KeyPath { hive, path: path.into() }
    }
    pub fn hklm(path: impl Into<String>) -> Self {
        Self::new(Hive::Hklm, path)
    }
    pub fn hku(hive: impl Into<String>, path: impl Into<String>) -> Self {
        Self::new(Hive::Hku(hive.into()), path)
    }
}

pub trait Registry: Send + Sync {
    fn get(&self, k: &KeyPath, name: &str) -> anyhow::Result<Option<RegData>>;
    /// Creates missing keys.
    fn set(&self, k: &KeyPath, name: &str, d: &RegData) -> anyhow::Result<()>;
    /// Ok if absent.
    fn delete_value(&self, k: &KeyPath, name: &str) -> anyhow::Result<()>;
    fn key_exists(&self, k: &KeyPath) -> anyhow::Result<bool>;
    /// Ok if absent.
    fn delete_tree(&self, k: &KeyPath) -> anyhow::Result<()>;
    /// Deletes the key only when it has no values and no subkeys. Ok if absent or not empty.
    fn delete_key_if_empty(&self, k: &KeyPath) -> anyhow::Result<()> {
        let _ = k;
        anyhow::bail!("delete_key_if_empty not implemented")
    }
    fn subkeys(&self, k: &KeyPath) -> anyhow::Result<Vec<String>>;
    fn values(&self, k: &KeyPath) -> anyhow::Result<Vec<(String, RegData)>>;
}

pub(crate) fn norm(path: &str) -> String {
    path.trim_matches('\\').to_lowercase()
}

fn hive_tag(h: &Hive) -> String {
    match h {
        Hive::Hklm => "hklm".into(),
        Hive::Hku(s) => format!("hku\\{}", s.to_lowercase()),
    }
}

#[derive(Default, Clone, Debug, PartialEq)]
struct Node {
    /// last path component, original case
    name: String,
    /// lowercase name -> (original name, data)
    values: BTreeMap<String, (String, RegData)>,
}

/// In-memory, case-insensitive registry for tests and dry runs.
#[derive(Default)]
pub struct FakeRegistry {
    // key: "<hive tag>|<normalized path>"; hive roots (empty path) always exist.
    keys: Mutex<BTreeMap<String, Node>>,
    /// Keys whose values can't be written, as when Windows refuses access.
    locked: Mutex<Vec<String>>,
}

pub type Snapshot = BTreeMap<String, BTreeMap<String, RegData>>;

impl FakeRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn id(k: &KeyPath) -> String {
        format!("{}|{}", hive_tag(&k.hive), norm(&k.path))
    }

    /// Full contents, for equality checks in tests.
    pub fn snapshot(&self) -> Snapshot {
        self.keys
            .lock()
            .unwrap()
            .iter()
            .map(|(k, n)| {
                (
                    k.clone(),
                    n.values.iter().map(|(lk, (_, d))| (lk.clone(), d.clone())).collect(),
                )
            })
            .collect()
    }

    /// Makes writes to `k` fail with "access denied".
    pub fn lock_key(&self, k: &KeyPath) {
        self.locked.lock().unwrap().push(Self::id(k));
    }

    pub fn create_key(&self, k: &KeyPath) {
        let mut keys = self.keys.lock().unwrap();
        Self::ensure(&mut keys, k);
    }

    fn ensure(keys: &mut BTreeMap<String, Node>, k: &KeyPath) {
        let tag = hive_tag(&k.hive);
        let trimmed = k.path.trim_matches('\\');
        if trimmed.is_empty() {
            return;
        }
        let mut acc = String::new();
        for comp in trimmed.split('\\') {
            if !acc.is_empty() {
                acc.push('\\');
            }
            acc.push_str(comp);
            let id = format!("{}|{}", tag, acc.to_lowercase());
            keys.entry(id).or_insert_with(|| Node {
                name: comp.to_string(),
                values: BTreeMap::new(),
            });
        }
    }
}

impl Registry for FakeRegistry {
    fn get(&self, k: &KeyPath, name: &str) -> anyhow::Result<Option<RegData>> {
        let keys = self.keys.lock().unwrap();
        Ok(keys
            .get(&Self::id(k))
            .and_then(|n| n.values.get(&name.to_lowercase()))
            .map(|(_, d)| d.clone()))
    }

    fn set(&self, k: &KeyPath, name: &str, d: &RegData) -> anyhow::Result<()> {
        if self.locked.lock().unwrap().contains(&Self::id(k)) {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
        }
        let mut keys = self.keys.lock().unwrap();
        if norm(&k.path).is_empty() {
            anyhow::bail!("cannot set values on a hive root in FakeRegistry");
        }
        Self::ensure(&mut keys, k);
        let node = keys.get_mut(&Self::id(k)).expect("ensured");
        node.values.insert(name.to_lowercase(), (name.to_string(), d.clone()));
        Ok(())
    }

    fn delete_value(&self, k: &KeyPath, name: &str) -> anyhow::Result<()> {
        let mut keys = self.keys.lock().unwrap();
        if let Some(n) = keys.get_mut(&Self::id(k)) {
            n.values.remove(&name.to_lowercase());
        }
        Ok(())
    }

    fn key_exists(&self, k: &KeyPath) -> anyhow::Result<bool> {
        if norm(&k.path).is_empty() {
            // HKLM always exists; an HKU subkey exists once anything was created under it.
            return Ok(match &k.hive {
                Hive::Hklm => true,
                h => {
                    let prefix = format!("{}|", hive_tag(h));
                    self.keys.lock().unwrap().keys().any(|id| id.starts_with(&prefix))
                }
            });
        }
        Ok(self.keys.lock().unwrap().contains_key(&Self::id(k)))
    }

    fn delete_tree(&self, k: &KeyPath) -> anyhow::Result<()> {
        let id = Self::id(k);
        let prefix = format!("{}\\", id);
        self.keys
            .lock()
            .unwrap()
            .retain(|key, _| key != &id && !key.starts_with(&prefix));
        Ok(())
    }

    fn delete_key_if_empty(&self, k: &KeyPath) -> anyhow::Result<()> {
        if norm(&k.path).is_empty() || !self.key_exists(k)? {
            return Ok(());
        }
        if self.values(k)?.is_empty() && self.subkeys(k)?.is_empty() {
            self.keys.lock().unwrap().remove(&Self::id(k));
        }
        Ok(())
    }

    fn subkeys(&self, k: &KeyPath) -> anyhow::Result<Vec<String>> {
        let tag = hive_tag(&k.hive);
        let base = norm(&k.path);
        let prefix = if base.is_empty() {
            format!("{}|", tag)
        } else {
            format!("{}|{}\\", tag, base)
        };
        let keys = self.keys.lock().unwrap();
        Ok(keys
            .iter()
            .filter(|(id, _)| id.starts_with(&prefix) && !id[prefix.len()..].contains('\\'))
            .map(|(_, n)| n.name.clone())
            .collect())
    }

    fn values(&self, k: &KeyPath) -> anyhow::Result<Vec<(String, RegData)>> {
        let keys = self.keys.lock().unwrap();
        Ok(keys
            .get(&Self::id(k))
            .map(|n| n.values.values().map(|(name, d)| (name.clone(), d.clone())).collect())
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_registry_is_case_insensitive() {
        let r = FakeRegistry::new();
        r.set(&KeyPath::hklm("Software\\X"), "Name", &RegData::Dword(5)).unwrap();
        assert_eq!(r.get(&KeyPath::hklm("SOFTWARE\\x"), "name").unwrap(), Some(RegData::Dword(5)));
        assert!(r.key_exists(&KeyPath::hklm("software")).unwrap());
    }

    #[test]
    fn subkeys_lists_direct_children_only() {
        let r = FakeRegistry::new();
        r.create_key(&KeyPath::hklm("A\\B\\C"));
        r.create_key(&KeyPath::hklm("A\\D"));
        let mut s = r.subkeys(&KeyPath::hklm("A")).unwrap();
        s.sort();
        assert_eq!(s, vec!["B".to_string(), "D".to_string()]);
    }

    #[test]
    fn delete_tree_removes_descendants_only() {
        let r = FakeRegistry::new();
        r.create_key(&KeyPath::hklm("A\\B\\C"));
        r.create_key(&KeyPath::hklm("A\\BB"));
        r.delete_tree(&KeyPath::hklm("A\\B")).unwrap();
        assert!(!r.key_exists(&KeyPath::hklm("A\\B\\C")).unwrap());
        assert!(r.key_exists(&KeyPath::hklm("A\\BB")).unwrap());
    }
}
