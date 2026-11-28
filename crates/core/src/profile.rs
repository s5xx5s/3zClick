use crate::tweak::Params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Profile {
    pub selected: Vec<String>,
    pub params: BTreeMap<String, Params>,
}

pub fn profile_path(base: &Path) -> PathBuf {
    base.join("config").join("profile.json")
}

pub fn load_profile(base: &Path) -> anyhow::Result<Profile> {
    match std::fs::read_to_string(profile_path(base)) {
        Ok(t) => Ok(serde_json::from_str(&t)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Profile::default()),
        Err(e) => Err(e.into()),
    }
}

pub fn save_profile(base: &Path, p: &Profile) -> anyhow::Result<()> {
    let path = profile_path(base);
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, serde_json::to_string_pretty(p)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load_profile(d.path()).unwrap(), Profile::default());
        let mut p = Profile {
            selected: vec!["look.dark".into()],
            ..Default::default()
        };
        p.params
            .insert("perf.dns".into(), [("provider".to_string(), "google".to_string())].into());
        save_profile(d.path(), &p).unwrap();
        assert_eq!(load_profile(d.path()).unwrap(), p);
    }
}
