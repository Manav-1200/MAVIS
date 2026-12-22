// mavis_core/src/privileged/packages.rs
//! The package manager's own commands for each operation, with fixed
//! arguments, and how their output is read. Package checks are never
//! skipped: no --nodeps, --overwrite or forced removal exists here.

use crate::sentinel::packages::PackageManager;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Manager {
    Pacman,
    Apt,
    Dnf,
    Zypper,
}

type Argv = Vec<String>;

fn argv(fixed: &[&str], names: &[String]) -> Argv {
    fixed.iter().map(|s| s.to_string()).chain(names.iter().cloned()).collect()
}

/// Files whose package must never be removed: without them the system
/// can't update, boot, log in or ask for a password. The running kernel's
/// modules folder is added when checked.
pub const PROTECTED_FILES: &[&str] = &[
    "/usr/bin/pacman",
    "/usr/bin/apt-get",
    "/usr/bin/dpkg",
    "/usr/bin/dnf",
    "/usr/bin/rpm",
    "/usr/bin/zypper",
    "/usr/lib/systemd/systemd",
    "/lib/systemd/systemd",
    "/usr/bin/sudo",
    "/usr/bin/su",
    "/usr/bin/login",
    "/usr/bin/bash",
    "/usr/lib/libc.so.6",
    "/usr/lib64/libc.so.6",
    "/lib/x86_64-linux-gnu/libc.so.6",
    "/usr/bin/mkinitcpio",
    "/usr/bin/dracut",
    "/usr/bin/timeshift",
    "/usr/bin/snapper",
    "/usr/bin/bwrap",
];

/// Tools that make what the computer starts from: an update to their
/// package is flagged.
pub const BOOT_FILES: &[&str] = &[
    "/usr/bin/mkinitcpio",
    "/usr/bin/dracut",
    "/usr/bin/booster",
    "/usr/sbin/update-initramfs",
    "/usr/bin/grub-install",
    "/usr/sbin/grub-install",
    "/usr/bin/limine",
];

impl Manager {
    /// The one managing this system, from its log, then its commands.
    pub fn detect() -> Option<Self> {
        match PackageManager::detect() {
            PackageManager::Pacman => Some(Manager::Pacman),
            PackageManager::Dpkg if super::on_path("apt-get") => Some(Manager::Apt),
            PackageManager::Rpm if super::on_path("dnf") => Some(Manager::Dnf),
            PackageManager::Rpm if super::on_path("zypper") => Some(Manager::Zypper),
            _ => None,
        }
    }

    /// Every step of a full update, in order.
    pub fn update(self) -> Vec<Argv> {
        match self {
            Manager::Pacman => vec![argv(&["pacman", "-Syu", "--noconfirm"], &[])],
            Manager::Apt => vec![argv(&["apt-get", "update"], &[]), argv(&["apt-get", "-y", "upgrade"], &[])],
            Manager::Dnf => vec![argv(&["dnf", "-y", "upgrade"], &[])],
            Manager::Zypper => vec![argv(&["zypper", "--non-interactive", "update"], &[])],
        }
    }

    pub fn install(self, names: &[String]) -> Argv {
        match self {
            Manager::Pacman => argv(&["pacman", "-S", "--needed", "--noconfirm"], names),
            Manager::Apt => argv(&["apt-get", "-y", "install"], names),
            Manager::Dnf => argv(&["dnf", "-y", "install"], names),
            Manager::Zypper => argv(&["zypper", "--non-interactive", "install"], names),
        }
    }

    pub fn remove(self, names: &[String]) -> Argv {
        match self {
            // -s: dependencies nothing else needs go too, as the preview said.
            Manager::Pacman => argv(&["pacman", "-Rs", "--noconfirm"], names),
            Manager::Apt => argv(&["apt-get", "-y", "remove"], names),
            Manager::Dnf => argv(&["dnf", "-y", "remove"], names),
            Manager::Zypper => argv(&["zypper", "--non-interactive", "remove"], names),
        }
    }

    /// What a removal would take, without removing anything.
    pub fn preview_remove(self, names: &[String]) -> Argv {
        match self {
            Manager::Pacman => argv(&["pacman", "-Rs", "--print", "--print-format", "%n"], names),
            Manager::Apt => argv(&["apt-get", "-s", "remove"], names),
            Manager::Dnf => argv(&["dnf", "remove", "--assumeno"], names),
            Manager::Zypper => argv(&["zypper", "--non-interactive", "remove", "--dry-run"], names),
        }
    }

    /// The package names a preview lists.
    pub fn read_preview(self, out: &str) -> Vec<String> {
        let mut names: Vec<String> = match self {
            Manager::Pacman => out.lines().map(str::trim).filter(|l| super::valid_package(l)).map(String::from).collect(),
            Manager::Apt => out.lines().filter_map(|l| l.strip_prefix("Remv ")).filter_map(|l| l.split_whitespace().next()).map(String::from).collect(),
            // A table under "Removing…" headings: the first column of each row.
            Manager::Dnf => {
                let mut inside = false;
                let mut found = Vec::new();
                for line in out.lines() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("Removing") {
                        inside = true;
                    } else if trimmed.is_empty() || trimmed.starts_with("Transaction") || trimmed.ends_with(':') {
                        inside = false;
                    } else if inside && line.starts_with(' ') {
                        if let Some(name) = trimmed.split_whitespace().next().filter(|n| super::valid_package(n)) {
                            found.push(name.to_string());
                        }
                    }
                }
                found
            }
            // "The following 2 packages are going to be REMOVED:" then names.
            Manager::Zypper => out
                .split("REMOVED:")
                .nth(1)
                .map(|rest| rest.split("\n\n").next().unwrap_or_default().split_whitespace().filter(|n| super::valid_package(n)).map(String::from).collect())
                .unwrap_or_default(),
        };
        names.sort();
        names.dedup();
        names
    }

    /// Succeeds when the package is installed.
    pub fn is_installed(self, name: &str) -> Argv {
        match self {
            Manager::Pacman => argv(&["pacman", "-Q", name], &[]),
            Manager::Apt => argv(&["dpkg-query", "-W", "-f=${db:Status-Abbrev}", name], &[]),
            Manager::Dnf | Manager::Zypper => argv(&["rpm", "-q", name], &[]),
        }
    }

    /// dpkg-query succeeds for removed packages too: its status says.
    pub fn installed_from(self, succeeded: bool, out: &str) -> bool {
        match self {
            Manager::Apt => succeeded && out.trim_start().starts_with("ii"),
            _ => succeeded,
        }
    }

    /// Succeeds when the repositories have a package of that name.
    pub fn in_repositories(self, name: &str) -> Argv {
        match self {
            Manager::Pacman => argv(&["pacman", "-Si", name], &[]),
            Manager::Apt => argv(&["apt-cache", "show", name], &[]),
            Manager::Dnf => argv(&["dnf", "-q", "info", name], &[]),
            Manager::Zypper => argv(&["zypper", "--non-interactive", "search", "--match-exact", name], &[]),
        }
    }

    /// Updates still waiting, and how to read them.
    pub fn pending(self) -> Argv {
        match self {
            Manager::Pacman => argv(&["pacman", "-Qu"], &[]),
            Manager::Apt => argv(&["apt-get", "-s", "upgrade"], &[]),
            Manager::Dnf => argv(&["dnf", "-q", "check-update"], &[]),
            Manager::Zypper => argv(&["zypper", "--non-interactive", "list-updates"], &[]),
        }
    }

    pub fn count_pending(self, code: Option<i32>, out: &str) -> usize {
        match self {
            // pacman -Qu ends with 1 when nothing waits.
            Manager::Pacman => out.lines().filter(|l| !l.trim().is_empty() && !l.contains("[ignored]")).count(),
            Manager::Apt => out.lines().filter(|l| l.starts_with("Inst ")).count(),
            // check-update ends with 100 when something waits.
            Manager::Dnf => match code {
                Some(100) => out.lines().filter(|l| !l.trim().is_empty() && !l.starts_with(' ')).count().max(1),
                _ => 0,
            },
            Manager::Zypper => out.lines().filter(|l| l.starts_with("v ")).count(),
        }
    }

    /// The package owning a file.
    pub fn owner_of(self, path: &str) -> Argv {
        match self {
            Manager::Pacman => argv(&["pacman", "-Qqo", path], &[]),
            Manager::Apt => argv(&["dpkg-query", "-S", path], &[]),
            Manager::Dnf | Manager::Zypper => argv(&["rpm", "-qf", "--qf", "%{NAME}\\n", path], &[]),
        }
    }

    pub fn read_owner(self, out: &str) -> Vec<String> {
        out.lines()
            .filter_map(|l| match self {
                // "libc6:amd64: /lib/x86_64-linux-gnu/libc.so.6"
                Manager::Apt => l.split(": ").next().map(|p| p.split(':').next().unwrap_or(p).split(", ").map(String::from).collect::<Vec<_>>()),
                _ => Some(vec![l.trim().to_string()]),
            })
            .flatten()
            .filter(|n| super::valid_package(n))
            .collect()
    }
}

/// Why a removal can't go ahead: it takes a protected package, or more
/// than was approved.
pub fn refuse_removal(going: &[String], approved: &[String], protected: &[String]) -> Option<String> {
    let kept: Vec<&str> = going.iter().filter(|n| protected.contains(n)).map(String::as_str).collect();
    if !kept.is_empty() {
        return Some(format!("it would remove {}, which the system needs to update, boot or log in. That's for you to do yourself", kept.join(", ")));
    }
    let more: Vec<&str> = going.iter().filter(|n| !approved.contains(n)).map(String::as_str).collect();
    if !more.is_empty() {
        return Some(format!("it would now also remove {}, which wasn't in what you approved", more.join(", ")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Every command is the manager's own, with no option that skips its checks.
    #[test]
    fn commands_never_skip_package_checks() {
        for m in [Manager::Pacman, Manager::Apt, Manager::Dnf, Manager::Zypper] {
            let mut all = m.update();
            all.push(m.install(&names(&["alpha"])));
            all.push(m.remove(&names(&["alpha"])));
            all.push(m.preview_remove(&names(&["alpha"])));
            for command in all {
                let joined = command.join(" ");
                assert!(!crate::safety::risk::breaks_packages(&joined), "{}", joined);
                for skip in ["-dd", "--nodeps", "--overwrite", "--force", "--allow-remove-essential", "--allow-downgrades"] {
                    assert!(!joined.contains(skip), "{}", joined);
                }
            }
        }
        assert_eq!(Manager::Pacman.remove(&names(&["alpha", "beta"])), names(&["pacman", "-Rs", "--noconfirm", "alpha", "beta"]));
    }

    /// Each manager's dry run is read for the names it would remove.
    #[test]
    fn previews_are_read() {
        assert_eq!(Manager::Pacman.read_preview("beta\nalpha\n"), names(&["alpha", "beta"]));
        let apt = "Reading package lists...\nRemv alpha [1.0-1]\nRemv libbeta1 [2.3]\n";
        assert_eq!(Manager::Apt.read_preview(apt), names(&["alpha", "libbeta1"]));
        let dnf = "Dependencies resolved.\n Package   Arch    Version   Repository  Size\nRemoving:\n alpha     x86_64  1.0-1     @fedora     1 M\nRemoving unused dependencies:\n libbeta   x86_64  2.3-1     @fedora     2 M\n\nTransaction Summary\n";
        assert_eq!(Manager::Dnf.read_preview(dnf), names(&["alpha", "libbeta"]));
        let zypper = "Reading installed packages...\nThe following 2 packages are going to be REMOVED:\n  alpha libbeta\n\n2 packages to remove.\n";
        assert_eq!(Manager::Zypper.read_preview(zypper), names(&["alpha", "libbeta"]));
        assert_eq!(Manager::Apt.read_owner("libc6:amd64: /lib/x86_64-linux-gnu/libc.so.6\n"), names(&["libc6"]));
        assert!(Manager::Apt.installed_from(true, "ii ") && !Manager::Apt.installed_from(true, "rc "));
        assert_eq!(Manager::Pacman.count_pending(Some(1), ""), 0);
        assert_eq!(Manager::Dnf.count_pending(Some(100), "alpha.x86_64  1.1  updates\n"), 1);
    }

    /// A removal never takes what the system needs, nor more than approved.
    #[test]
    fn removals_take_only_what_was_approved() {
        let approved = names(&["alpha", "libbeta"]);
        assert_eq!(refuse_removal(&names(&["alpha", "libbeta"]), &approved, &names(&["glibc"])), None);
        assert!(refuse_removal(&names(&["alpha", "glibc"]), &names(&["alpha", "glibc"]), &names(&["glibc"])).unwrap().contains("glibc"));
        assert!(refuse_removal(&names(&["alpha", "gamma"]), &approved, &[]).unwrap().contains("gamma"));
    }
}