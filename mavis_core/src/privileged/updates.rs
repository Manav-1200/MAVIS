// mavis_core/src/privileged/updates.rs
//! An update read before it runs: what would change, and which parts are
//! risky. Code decides the class from the evidence; the model only words it.

use super::packages::Manager;
use super::news::Item;

/// One package the update would change.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pending {
    pub name: String,
    pub old: Option<String>,
    pub new: Option<String>,
    pub removed: bool,
}

/// What a package is to the system, when that makes changing it risky.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    Kernel,
    GraphicsDriver,
    Dkms,
    Boot,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Class {
    /// A specific source says so: the distribution's news.
    Known,
    /// Nothing says it will break, but this kind of change can.
    Potential,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Risk {
    pub class: Class,
    pub what: String,
    /// Why, so it can be checked.
    pub evidence: String,
}

/// How long distribution news counts as current.
const NEWS_DAYS: i64 = 30;

impl Manager {
    /// What an update would change, without changing anything. pacman's
    /// own database isn't synced for this: syncing without upgrading leaves
    /// a partial upgrade behind.
    pub fn preview_update(self) -> Vec<Vec<String>> {
        let argv = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        match self {
            Manager::Pacman if super::on_path("checkupdates") => vec![argv(&["checkupdates"])],
            Manager::Pacman => vec![argv(&["pacman", "-Qu"])],
            Manager::Apt => vec![argv(&["apt-get", "update"]), argv(&["apt-get", "-s", "upgrade"])],
            Manager::Dnf => vec![argv(&["dnf", "-q", "check-update"])],
            Manager::Zypper => vec![argv(&["zypper", "--non-interactive", "list-updates"])],
        }
    }

    /// Whether the preview is from a fresh look at the repositories.
    pub fn preview_is_fresh(self) -> bool {
        !(self == Manager::Pacman && !super::on_path("checkupdates"))
    }

    pub fn read_update(self, out: &str) -> Vec<Pending> {
        let pending = |name: &str, old: Option<&str>, new: Option<&str>, removed: bool| {
            super::valid_package(name).then(|| Pending { name: name.into(), old: old.map(String::from), new: new.map(String::from), removed })
        };
        out.lines()
            .filter_map(|line| {
                let words: Vec<&str> = line.split_whitespace().collect();
                match self {
                    // "linux 6.12.1.arch1-1 -> 6.12.2.arch1-1"
                    Manager::Pacman => match words.as_slice() {
                        [name, old, "->", new, ..] => pending(name, Some(old), Some(new), false),
                        _ => None,
                    },
                    // "Inst alpha [1.0] (1.1 Ubuntu:24.04/noble-updates [amd64])", "Remv beta [2.0]"
                    Manager::Apt => match words.as_slice() {
                        ["Inst", name, old, new, ..] if old.starts_with('[') => pending(name, Some(old.trim_matches(['[', ']'])), Some(new.trim_start_matches('(')), false),
                        ["Inst", name, new, ..] => pending(name, None, Some(new.trim_start_matches('(')), false),
                        ["Remv", name, ..] => pending(name, None, None, true),
                        _ => None,
                    },
                    // "alpha.x86_64   1.1-1.fc41   updates"
                    Manager::Dnf => match words.as_slice() {
                        [name_arch, new, _repo] if !line.starts_with(' ') => pending(name_arch.rsplit_once('.').map_or(*name_arch, |(n, _)| n), None, Some(new), false),
                        _ => None,
                    },
                    // "v | repo | alpha | 1.0 | 1.1 | x86_64"
                    Manager::Zypper => {
                        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
                        match cells.as_slice() {
                            ["v", _, name, old, new, ..] => pending(name, Some(old), Some(new), false),
                            _ => None,
                        }
                    }
                }
            })
            .collect()
    }
}

/// The role a pending package plays, from the owners the service found
/// (`roles`) and from how distributions name kernels, drivers and DKMS.
fn role_of(name: &str, roles: &[(String, String)]) -> Option<Role> {
    let found = roles.iter().find(|(package, _)| package == name).map(|(_, role)| role.as_str());
    match found {
        Some("kernel") => return Some(Role::Kernel),
        Some("graphics driver") => return Some(Role::GraphicsDriver),
        Some("boot") => return Some(Role::Boot),
        _ => {}
    }
    if name.starts_with("linux-image-") || name == "kernel" || name.starts_with("kernel-core") || name.starts_with("kernel-default") {
        Some(Role::Kernel)
    } else if name.ends_with("-dkms") || name == "dkms" {
        Some(Role::Dkms)
    } else if name.starts_with("nvidia") {
        Some(Role::GraphicsDriver)
    } else {
        None
    }
}

fn change(p: &Pending) -> String {
    match (&p.old, &p.new) {
        (Some(old), Some(new)) => format!("{} {} to {}", p.name, old, new),
        (None, Some(new)) => format!("{} to {}", p.name, new),
        _ => p.name.clone(),
    }
}

/// The risks in an update, each with its evidence.
pub fn risks(pending: &[Pending], roles: &[(String, String)], news: &[Item], now: chrono::DateTime<chrono::Utc>) -> Vec<Risk> {
    let mut found = Vec::new();
    for p in pending {
        let potential = |what: String, evidence: String| Risk { class: Class::Potential, what, evidence };
        if p.removed {
            found.push(potential(format!("{} would be removed", p.name), "the package manager's plan for the update".into()));
            continue;
        }
        let risk = match role_of(&p.name, roles) {
            Some(Role::Kernel) => potential(format!("a new kernel: {}. It needs a restart, and DKMS modules are rebuilt for it", change(p)), format!("{} is a kernel package", p.name)),
            Some(Role::GraphicsDriver) => potential(format!("a new graphics driver: {}. It needs a restart, and the driver and its module must match", change(p)), format!("{} is the graphics driver's package", p.name)),
            Some(Role::Dkms) => potential(format!("a module built by DKMS: {}. It's rebuilt for each kernel, and a failed build leaves that driver out", change(p)), format!("{} is built by DKMS", p.name)),
            Some(Role::Boot) => potential(format!("a boot tool: {}. It makes what the computer starts from", change(p)), format!("{} owns a boot or initramfs tool", p.name)),
            None => continue,
        };
        found.push(risk);
    }
    // Recent warnings from the distribution's news, read when they asked for it.
    for item in news.iter().filter(|i| i.warns() && (now - i.date).num_days() <= NEWS_DAYS) {
        let named: Vec<&str> = pending.iter().filter(|p| item.mentions(&p.name)).map(|p| p.name.as_str()).collect();
        let what = match named.is_empty() {
            true => format!("the news from {} says: \"{}\"", item.date.format("%-d %B"), item.title),
            false => format!("the news from {} says \"{}\", about {}, which this update changes", item.date.format("%-d %B"), item.title, named.join(", ")),
        };
        found.push(Risk { class: Class::Known, what, evidence: item.link.clone() });
    }
    found
}

/// The risks now, with the news read last time.
pub fn risks_now(pending: &[Pending], roles: &[(String, String)]) -> Vec<Risk> {
    risks(pending, roles, &super::news::kept(), chrono::Utc::now())
}

/// The risks as said in the question: known ones first.
pub fn described(risks: &[Risk]) -> Vec<String> {
    let mut sorted: Vec<&Risk> = risks.iter().collect();
    sorted.sort_by_key(|r| r.class != Class::Known);
    sorted
        .iter()
        .map(|r| match r.class {
            Class::Known => format!("Known issue: {} ({})", r.what, r.evidence),
            Class::Potential => format!("Potential risk: {} ({})", r.what, r.evidence),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn day(d: u32) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc.with_ymd_and_hms(2026, 1, d, 9, 0, 0).unwrap()
    }

    /// Each manager's list of updates is read.
    #[test]
    fn updates_are_read() {
        let pacman = Manager::Pacman.read_update("linux 6.12.1.arch1-1 -> 6.12.2.arch1-1\nalpha 1.0-1 -> 1.1-1\n");
        assert_eq!(pacman[0], Pending { name: "linux".into(), old: Some("6.12.1.arch1-1".into()), new: Some("6.12.2.arch1-1".into()), removed: false });
        assert_eq!(pacman.len(), 2);
        let apt = Manager::Apt.read_update("Inst alpha [1.0] (1.1 Ubuntu:24.04/noble-updates [amd64])\nInst linux-image-6.8.0-60 (6.8.0-60.63 Ubuntu [amd64])\nRemv beta [2.0]\nConf alpha (1.1)\n");
        assert_eq!(apt.iter().map(|p| (p.name.as_str(), p.removed)).collect::<Vec<_>>(), [("alpha", false), ("linux-image-6.8.0-60", false), ("beta", true)]);
        assert_eq!(apt[0].old.as_deref(), Some("1.0"));
        assert_eq!(Manager::Dnf.read_update("alpha.x86_64   1.1-1.fc41   updates\n")[0].name, "alpha");
        assert_eq!(Manager::Zypper.read_update("S | Repository | Name | Current Version | Available Version | Arch\nv | main | alpha | 1.0 | 1.1 | x86_64\n")[0].new.as_deref(), Some("1.1"));
    }

    /// Kernels, drivers, DKMS, boot tools and removals are flagged; the
    /// rest isn't.
    #[test]
    fn risky_changes_are_flagged_with_evidence() {
        let pending = Manager::Pacman.read_update("linux 6.12.1-1 -> 6.12.2-1\nnvidia-open 560.1-1 -> 565.1-1\nalpha 1.0-1 -> 1.1-1\nmkinitcpio 39-1 -> 40-1\n");
        let roles = vec![("linux".to_string(), "kernel".to_string()), ("mkinitcpio".to_string(), "boot".to_string())];
        let found = risks(&pending, &roles, &[], day(10));
        assert_eq!(found.len(), 3, "{:#?}", found);
        assert!(found.iter().all(|r| r.class == Class::Potential));
        assert!(found[0].what.contains("new kernel") && found[0].what.contains("6.12.1-1 to 6.12.2-1"));
        assert!(found[1].what.contains("graphics driver") && found[2].what.contains("boot tool"));
        assert!(risks(&pending[2..3], &roles, &[], day(10)).is_empty(), "an ordinary update has none");
    }

    /// Recent warnings in the news are known issues, linked; old ones and
    /// ordinary news aren't.
    #[test]
    fn news_warnings_are_known_issues() {
        let item = |title: &str, text: &str, d: u32| Item { title: title.into(), date: day(d), link: format!("https://news.test/{}", d), text: text.into() };
        let news = vec![
            item("alpha requires manual intervention", "Remove alpha-extra before updating alpha.", 20),
            item("New mirrors", "More mirrors.", 21),
            item("beta malware found in the AUR", "Remove beta.", 1),
        ];
        let pending = Manager::Pacman.read_update("alpha 1.0-1 -> 1.1-1\n");
        let found = risks(&pending, &[], &news, chrono::Utc.with_ymd_and_hms(2026, 2, 5, 9, 0, 0).unwrap());
        assert_eq!(found.len(), 1, "{:#?}", found);
        assert_eq!(found[0].class, Class::Known);
        assert!(found[0].what.contains("about alpha") && found[0].evidence == "https://news.test/20");
        assert!(described(&found)[0].starts_with("Known issue:"));
    }
}