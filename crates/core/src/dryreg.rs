use crate::log::Logger;
use crate::registry::{KeyPath, RegData, Registry};
use std::sync::Arc;

/// Dry-run registry: reads pass through, writes are only logged.
pub struct DryRegistry {
    pub inner: Arc<dyn Registry>,
    pub log: Arc<Logger>,
}

impl Registry for DryRegistry {
    fn get(&self, k: &KeyPath, name: &str) -> anyhow::Result<Option<RegData>> {
        self.inner.get(k, name)
    }
    fn set(&self, k: &KeyPath, name: &str, d: &RegData) -> anyhow::Result<()> {
        self.log
            .line(&format!("DRY: reg set {:?}\\{} [{name}] = {d:?}", k.hive, k.path));
        Ok(())
    }
    fn delete_value(&self, k: &KeyPath, name: &str) -> anyhow::Result<()> {
        self.log.line(&format!("DRY: reg delete {:?}\\{} [{name}]", k.hive, k.path));
        Ok(())
    }
    fn key_exists(&self, k: &KeyPath) -> anyhow::Result<bool> {
        self.inner.key_exists(k)
    }
    fn delete_tree(&self, k: &KeyPath) -> anyhow::Result<()> {
        self.log.line(&format!("DRY: reg delete-tree {:?}\\{}", k.hive, k.path));
        Ok(())
    }
    fn delete_key_if_empty(&self, k: &KeyPath) -> anyhow::Result<()> {
        self.log.line(&format!("DRY: reg delete-if-empty {:?}\\{}", k.hive, k.path));
        Ok(())
    }
    fn subkeys(&self, k: &KeyPath) -> anyhow::Result<Vec<String>> {
        self.inner.subkeys(k)
    }
    fn values(&self, k: &KeyPath) -> anyhow::Result<Vec<(String, RegData)>> {
        self.inner.values(k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::FakeRegistry;

    #[test]
    fn dry_registry_never_writes() {
        let inner = Arc::new(FakeRegistry::new());
        inner.set(&KeyPath::hklm("A"), "x", &RegData::Dword(1)).unwrap();
        let log = Arc::new(Logger::memory());
        let d = DryRegistry {
            inner: inner.clone(),
            log: log.clone(),
        };
        d.set(&KeyPath::hklm("A"), "x", &RegData::Dword(2)).unwrap();
        d.delete_tree(&KeyPath::hklm("A")).unwrap();
        assert_eq!(d.get(&KeyPath::hklm("A"), "x").unwrap(), Some(RegData::Dword(1)));
        assert_eq!(log.lines().len(), 2);
    }
}
