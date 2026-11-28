use crate::ctx::{Ctx, RegLoc, UserKind};
use crate::registry::RegData;
use crate::undo::{set_value, UndoRecord};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord, Default)]
pub enum Needs {
    #[default]
    None,
    Logoff,
    Reboot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Section {
    Language,
    Appearance,
    Apps,
    Privacy,
    Performance,
    Typing,
    Region,
    Carry,
    Updates,
}

#[derive(Clone, Debug, Serialize)]
pub enum ParamKind {
    Choice {
        options: Vec<(String, String)>,
        default: String,
    },
    Text {
        default: String,
    },
    /// A keyboard shortcut the user presses, e.g. "Ctrl+Alt+Space".
    Hotkey {
        default: String,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct ParamSpec {
    pub key: String,
    pub label_ar: String,
    pub kind: ParamKind,
}

impl ParamSpec {
    pub fn choice(key: &str, label_ar: &str, options: &[(&str, &str)], default: &str) -> Self {
        ParamSpec {
            key: key.into(),
            label_ar: label_ar.into(),
            kind: ParamKind::Choice {
                options: options.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
                default: default.into(),
            },
        }
    }
    pub fn text(key: &str, label_ar: &str, default: &str) -> Self {
        ParamSpec {
            key: key.into(),
            label_ar: label_ar.into(),
            kind: ParamKind::Text { default: default.into() },
        }
    }
    pub fn default_value(&self) -> &str {
        match &self.kind {
            ParamKind::Choice { default, .. } | ParamKind::Text { default } | ParamKind::Hotkey { default } => default,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct TweakInfo {
    pub id: String,
    pub section: Section,
    pub title_ar: String,
    pub desc_ar: String,
    pub needs: Needs,
    pub reversible: bool,
    pub params: Vec<ParamSpec>,
    pub min_build: Option<u32>,
}

impl TweakInfo {
    pub fn new(id: &str, section: Section, title_ar: &str, desc_ar: &str, needs: Needs) -> Self {
        TweakInfo {
            id: id.into(),
            section,
            title_ar: title_ar.into(),
            desc_ar: desc_ar.into(),
            needs,
            reversible: true,
            params: vec![],
            min_build: None,
        }
    }
    pub fn min_build(mut self, b: u32) -> Self {
        self.min_build = Some(b);
        self
    }
    pub fn irreversible(mut self) -> Self {
        self.reversible = false;
        self
    }
    pub fn param(mut self, p: ParamSpec) -> Self {
        self.params.push(p);
        self
    }
}

pub type Params = BTreeMap<String, String>;

/// Value of param `key`, falling back to the spec's default.
pub fn param<'a>(info: &'a TweakInfo, p: &'a Params, key: &str) -> &'a str {
    if let Some(v) = p.get(key) {
        return v;
    }
    info.params
        .iter()
        .find(|s| s.key == key)
        .map(|s| s.default_value())
        .unwrap_or("")
}

#[derive(Default, Debug)]
pub struct Applied {
    pub undo: Vec<UndoRecord>,
    pub notes: Vec<String>,
    pub skipped: Option<String>,
}

impl Applied {
    pub fn skipped(reason: impl Into<String>) -> Self {
        Applied {
            skipped: Some(reason.into()),
            ..Default::default()
        }
    }
}

pub trait Tweak: Send + Sync {
    fn info(&self) -> TweakInfo;
    /// Push undo records into `out.undo` *before* each change, so a mid-way error keeps them.
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()>;
    fn is_applied(&self, _ctx: &Ctx) -> anyhow::Result<Option<bool>> {
        Ok(None)
    }
    /// Static registry values, for tweaks that are pure registry writes.
    fn reg_values(&self) -> Option<&[RegVal]> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Machine,
    AllUsers,
    AllUsersAndWelcome,
}

pub const ALL_USERS: &[UserKind] = &[UserKind::Current, UserKind::Other, UserKind::Default];
pub const ALL_USERS_AND_WELCOME: &[UserKind] = &[UserKind::Current, UserKind::Other, UserKind::Default, UserKind::WelcomeScreen];

/// All locations a target expands to in this context.
pub fn target_locs(ctx: &Ctx, target: Target, path: &str) -> Vec<RegLoc> {
    let kinds = match target {
        Target::Machine => return vec![RegLoc::machine(path)],
        Target::AllUsers => ALL_USERS,
        Target::AllUsersAndWelcome => ALL_USERS_AND_WELCOME,
    };
    ctx.users_of(kinds)
        .into_iter()
        .map(|u| RegLoc::user(u.user_ref.clone(), path))
        .collect()
}

#[derive(Clone, Debug)]
pub struct RegVal {
    pub target: Target,
    pub path: &'static str,
    pub name: &'static str,
    pub data: RegData,
}

pub fn dw(target: Target, path: &'static str, name: &'static str, v: u32) -> RegVal {
    RegVal {
        target,
        path,
        name,
        data: RegData::Dword(v),
    }
}
pub fn sz(target: Target, path: &'static str, name: &'static str, v: &str) -> RegVal {
    RegVal {
        target,
        path,
        name,
        data: RegData::Sz(v.into()),
    }
}

pub struct RegTweak {
    pub info: TweakInfo,
    pub values: Vec<RegVal>,
}

impl Tweak for RegTweak {
    fn info(&self) -> TweakInfo {
        self.info.clone()
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        for v in &self.values {
            for loc in target_locs(ctx, v.target, v.path) {
                set_value(ctx, &loc, v.name, v.data.clone(), &mut out.undo)?;
            }
        }
        Ok(())
    }
    fn is_applied(&self, ctx: &Ctx) -> anyhow::Result<Option<bool>> {
        for v in &self.values {
            let loc = match v.target {
                Target::Machine => RegLoc::machine(v.path),
                _ => match ctx.current_user() {
                    Some(u) => RegLoc::user(u.user_ref.clone(), v.path),
                    None => continue,
                },
            };
            if ctx.reg.get(&ctx.key(&loc)?, v.name)? != Some(v.data.clone()) {
                return Ok(Some(false));
            }
        }
        Ok(Some(true))
    }
    fn reg_values(&self) -> Option<&[RegVal]> {
        Some(&self.values)
    }
}

pub fn reg_tweak(info: TweakInfo, values: Vec<RegVal>) -> Box<dyn Tweak> {
    Box::new(RegTweak { info, values })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::{fake, CUR, OTHER};
    use crate::registry::{KeyPath, Registry};

    fn t() -> RegTweak {
        RegTweak {
            info: TweakInfo::new("t", Section::Appearance, "t", "t", Needs::None),
            values: vec![
                dw(Target::Machine, "SOFTWARE\\M", "m", 1),
                dw(Target::AllUsers, "Software\\U", "u", 0),
            ],
        }
    }

    #[test]
    fn regtweak_writes_machine_and_all_users_not_welcome() {
        let (ctx, f) = fake();
        let mut a = Applied::default();
        t().apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(
            f.reg.get(&KeyPath::hklm("SOFTWARE\\M"), "m").unwrap(),
            Some(RegData::Dword(1))
        );
        for hive in [CUR.to_string(), format!("3zClick_{OTHER}"), "3zClick_Default".into()] {
            assert_eq!(
                f.reg.get(&KeyPath::hku(hive, "Software\\U"), "u").unwrap(),
                Some(RegData::Dword(0))
            );
        }
        assert!(!f.reg.key_exists(&KeyPath::hku(".DEFAULT", "Software\\U")).unwrap());
        assert!(crate::undo::replay(&ctx, &a.undo).is_empty());
        assert!(f.reg.snapshot().is_empty());
    }

    #[test]
    fn regtweak_is_applied_checks_machine_and_current_user() {
        let (ctx, f) = fake();
        assert_eq!(t().is_applied(&ctx).unwrap(), Some(false));
        t().apply(&ctx, &Params::new(), &mut Applied::default()).unwrap();
        assert_eq!(t().is_applied(&ctx).unwrap(), Some(true));
        f.reg.set(&KeyPath::hku(CUR, "Software\\U"), "u", &RegData::Dword(5)).unwrap();
        assert_eq!(t().is_applied(&ctx).unwrap(), Some(false));
    }

    #[test]
    fn welcome_target_includes_default_hive() {
        let (ctx, _f) = fake();
        let locs = target_locs(&ctx, Target::AllUsersAndWelcome, "X");
        assert_eq!(locs.len(), 4);
        assert_eq!(target_locs(&ctx, Target::Machine, "X"), vec![RegLoc::machine("X")]);
    }
}
