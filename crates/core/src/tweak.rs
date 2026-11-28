//! The `Tweak` trait and the declarative building blocks shared by every tweak.

use crate::ctx::{Ctx, RegLoc, UserKind};
use crate::registry::RegData;
use crate::undo::{set_value, UndoRecord};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zclick_i18n::{lookup, tf, Lang};

/// What the user has to do before a change takes full effect.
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

/// A catalog key plus its placeholder values, rendered in whatever language is active at display time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Text {
    pub key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<(String, String)>,
}

impl Text {
    pub fn new(key: impl Into<String>) -> Self {
        Text {
            key: key.into(),
            args: vec![],
        }
    }

    pub fn with(mut self, name: &str, value: impl Into<String>) -> Self {
        self.args.push((name.into(), value.into()));
        self
    }

    pub fn render(&self, lang: Lang) -> String {
        let args: Vec<(&str, &str)> = self.args.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        tf(lang, &self.key, &args)
    }
}

#[derive(Clone, Debug, Serialize)]
pub enum ParamKind {
    /// One of `options` (values). Labels come from `opt.<tweak>.<param>.<value>`, or the value itself.
    Choice {
        options: Vec<String>,
        default: String,
    },
    Text {
        default: String,
    },
    /// A keyboard shortcut the user presses, e.g. "Ctrl+Shift+Space".
    Hotkey {
        default: String,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct ParamSpec {
    pub key: String,
    pub kind: ParamKind,
}

impl ParamSpec {
    pub fn choice(key: &str, options: &[&str], default: &str) -> Self {
        ParamSpec {
            key: key.into(),
            kind: ParamKind::Choice {
                options: options.iter().map(|o| o.to_string()).collect(),
                default: default.into(),
            },
        }
    }

    pub fn text(key: &str, default: &str) -> Self {
        ParamSpec {
            key: key.into(),
            kind: ParamKind::Text { default: default.into() },
        }
    }

    pub fn hotkey(key: &str, default: &str) -> Self {
        ParamSpec {
            key: key.into(),
            kind: ParamKind::Hotkey { default: default.into() },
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
    pub title: Text,
    pub desc: Text,
    pub needs: Needs,
    pub reversible: bool,
    pub params: Vec<ParamSpec>,
    pub min_build: Option<u32>,
    /// What the tweak is about when that is a name, such as the app an install tweak installs.
    pub subject: Option<String>,
}

impl TweakInfo {
    /// Title and description come from `tweak.<id>.title` and `tweak.<id>.desc`.
    pub fn new(id: &str, section: Section, needs: Needs) -> Self {
        TweakInfo {
            id: id.into(),
            section,
            title: Text::new(format!("tweak.{id}.title")),
            desc: Text::new(format!("tweak.{id}.desc")),
            needs,
            reversible: true,
            params: vec![],
            min_build: None,
            subject: None,
        }
    }

    pub fn texts(mut self, title: Text, desc: Text) -> Self {
        self.title = title;
        self.desc = desc;
        self
    }

    pub fn subject(mut self, name: impl Into<String>) -> Self {
        self.subject = Some(name.into());
        self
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

    pub fn param_label(&self, lang: Lang, param: &str) -> String {
        tf(lang, &format!("param.{}.{param}", self.id), &[])
    }

    pub fn option_label(&self, lang: Lang, param: &str, value: &str) -> String {
        lookup(lang, &format!("opt.{}.{param}.{value}", self.id))
            .unwrap_or(value)
            .to_string()
    }
}

/// A tweak as the UI shows it: every text resolved in one language.
#[derive(Clone, Debug, Serialize)]
pub struct TweakView {
    pub id: String,
    pub section: Section,
    pub title: String,
    pub desc: String,
    pub needs: Needs,
    pub reversible: bool,
    pub min_build: Option<u32>,
    pub params: Vec<ParamView>,
    pub applied: Option<bool>,
    pub subject: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ParamView {
    pub key: String,
    pub label: String,
    /// "choice", "text" or "hotkey".
    pub kind: &'static str,
    pub default: String,
    /// `(value, label)` pairs for a choice.
    pub options: Vec<(String, String)>,
}

impl TweakInfo {
    pub fn view(&self, lang: Lang, applied: Option<bool>) -> TweakView {
        let params = self
            .params
            .iter()
            .map(|p| {
                let (kind, default, options) = match &p.kind {
                    ParamKind::Choice { options, default } => (
                        "choice",
                        default.clone(),
                        options
                            .iter()
                            .map(|o| (o.clone(), self.option_label(lang, &p.key, o)))
                            .collect(),
                    ),
                    ParamKind::Text { default } => ("text", default.clone(), vec![]),
                    ParamKind::Hotkey { default } => ("hotkey", default.clone(), vec![]),
                };
                ParamView {
                    key: p.key.clone(),
                    label: self.param_label(lang, &p.key),
                    kind,
                    default,
                    options,
                }
            })
            .collect();
        TweakView {
            id: self.id.clone(),
            section: self.section,
            title: self.title.render(lang),
            desc: self.desc.render(lang),
            needs: self.needs,
            reversible: self.reversible,
            min_build: self.min_build,
            params,
            applied,
            subject: self.subject.clone(),
        }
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

/// The outcome of one `apply`: undo records, notes for the report, or a reason it was skipped.
#[derive(Default, Debug)]
pub struct Applied {
    pub undo: Vec<UndoRecord>,
    pub notes: Vec<String>,
    pub skipped: Option<String>,
}

pub trait Tweak: Send + Sync {
    fn info(&self) -> TweakInfo;

    /// Applies the tweak. Undo records are pushed to `out.undo` *before* each change, so a failure
    /// part-way through still leaves everything already changed undoable.
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()>;

    /// Whether the PC already has this tweak, for the "applied" badge. `None`: can't tell.
    fn is_applied(&self, _ctx: &Ctx) -> anyhow::Result<Option<bool>> {
        Ok(None)
    }

    /// Whether applying with these options would change nothing; such items are skipped.
    fn is_applied_with(&self, ctx: &Ctx, _p: &Params) -> anyhow::Result<Option<bool>> {
        self.is_applied(ctx)
    }

    /// The registry values of a pure-registry tweak.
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

/// Every registry location `target` stands for in this context.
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

/// A tweak that only writes fixed registry values.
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

    /// Checks machine values and the current user only.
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
            info: TweakInfo::new("t", Section::Appearance, Needs::None),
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
        assert_eq!(target_locs(&ctx, Target::AllUsersAndWelcome, "X").len(), 4);
        assert_eq!(target_locs(&ctx, Target::Machine, "X"), vec![RegLoc::machine("X")]);
    }

    #[test]
    fn text_renders_in_each_language_with_args() {
        let text = Text::new("app.install.title").with("name", "VLC");
        assert_eq!(text.render(Lang::En), "Install VLC");
        assert_eq!(text.render(Lang::Ar), "تثبيت VLC");
    }

    #[test]
    fn view_resolves_every_text() {
        let info = TweakInfo::new("perf.dns", Section::Performance, Needs::None).param(ParamSpec::choice(
            "provider",
            &["cloudflare", "auto"],
            "cloudflare",
        ));
        let v = info.view(Lang::En, Some(true));
        assert_eq!(v.title, zclick_i18n::t(Lang::En, "tweak.perf.dns.title"));
        assert_eq!(v.params[0].label, "Server");
        assert_eq!(v.params[0].kind, "choice");
        assert_eq!(
            v.params[0].options[1],
            ("auto".to_string(), "Automatic (from the router)".to_string())
        );
        assert_eq!(v.applied, Some(true));
    }

    #[test]
    fn option_label_falls_back_to_value() {
        let info = TweakInfo::new("x.y", Section::Typing, Needs::None);
        assert_eq!(info.option_label(Lang::En, "p", "Alt+Shift"), "Alt+Shift");
    }
}
