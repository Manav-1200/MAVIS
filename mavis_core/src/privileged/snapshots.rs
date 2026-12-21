// mavis_core/src/privileged/snapshots.rs
//! Snapshots through the tool the system uses (Timeshift or Snapper): list,
//! make one, and delete one by its exact name. Never the newest or the only
//! one, never several at once, and never a restore.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    Timeshift,
    Snapper,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub name: String,
    pub description: String,
}

type Argv = Vec<String>;

fn argv(parts: &[&str]) -> Argv {
    parts.iter().map(|s| s.to_string()).collect()
}

/// A snapshot name as the tools write them: Timeshift's date and time, or
/// Snapper's number.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c))
}

impl Tool {
    pub fn detect() -> Option<Self> {
        if super::on_path("timeshift") {
            Some(Tool::Timeshift)
        } else if super::on_path("snapper") {
            Some(Tool::Snapper)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Timeshift => "Timeshift",
            Tool::Snapper => "Snapper",
        }
    }

    pub fn list(self) -> Argv {
        match self {
            Tool::Timeshift => argv(&["timeshift", "--list", "--scripted"]),
            Tool::Snapper => argv(&["snapper", "--csvout", "list", "--columns", "number,description"]),
        }
    }

    pub fn create(self, comment: &str) -> Argv {
        match self {
            Tool::Timeshift => argv(&["timeshift", "--create", "--comments", comment, "--scripted"]),
            Tool::Snapper => argv(&["snapper", "create", "--description", comment]),
        }
    }

    pub fn delete(self, name: &str) -> Argv {
        match self {
            Tool::Timeshift => argv(&["timeshift", "--delete", "--snapshot", name, "--scripted"]),
            Tool::Snapper => argv(&["snapper", "delete", name]),
        }
    }

    /// The snapshots a listing shows, oldest first.
    pub fn read_list(self, out: &str) -> Vec<Snapshot> {
        match self {
            // "0    >  2026-12-20_21-47-01  O     Before update"
            Tool::Timeshift => out
                .lines()
                .filter_map(|line| {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    if words.len() < 3 || words[1] != ">" || words[0].parse::<u32>().is_err() || !valid_name(words[2]) {
                        return None;
                    }
                    let mut rest = &words[3..];
                    if rest.first().is_some_and(|t| t.len() <= 5 && t.chars().all(|c| "OBHDWM".contains(c))) {
                        rest = &rest[1..];
                    }
                    Some(Snapshot { name: words[2].to_string(), description: rest.join(" ") })
                })
                .collect(),
            // "number,description", then "1,Before the update"; 0 is the live system.
            Tool::Snapper => out
                .lines()
                .skip(1)
                .filter_map(|line| {
                    let (number, description) = line.split_once(',')?;
                    let number = number.trim();
                    (number.parse::<u32>().ok()? > 0).then(|| Snapshot { name: number.to_string(), description: description.trim().trim_matches('"').to_string() })
                })
                .collect(),
        }
    }
}

/// A snapshot as it's said: Timeshift's names are its date and time
/// ("21 December 2026, 22:30"); Snapper's are numbers ("snapshot 12").
pub fn spoken(snapshot: &Snapshot) -> String {
    let when = chrono::NaiveDateTime::parse_from_str(&snapshot.name, "%Y-%m-%d_%H-%M-%S")
        .map(|t| format!("from {}", t.format("%-d %B %Y, %H:%M")))
        .unwrap_or_else(|_| format!("number {}", snapshot.name));
    match snapshot.description.is_empty() {
        true => when,
        false => format!("{} (\"{}\")", when, snapshot.description),
    }
}

/// Why a snapshot can't be deleted, if it can't.
pub fn refuse_delete(list: &[Snapshot], name: &str) -> Option<String> {
    if !list.iter().any(|s| s.name == name) {
        return Some(format!("there's no snapshot called {}", name));
    }
    if list.len() < 2 {
        return Some("it's the only snapshot, so nothing would be left to go back to".into());
    }
    if list.last().is_some_and(|s| s.name == name) {
        return Some("it's the newest snapshot, the one to go back to".into());
    }
    None
}

/// After a delete: exactly that one is gone, and every other is still there.
pub fn deleted_only(before: &[Snapshot], after: &[Snapshot], name: &str) -> Result<(), String> {
    let lost: Vec<&str> = before.iter().filter(|s| s.name != name && !after.contains(s)).map(|s| s.name.as_str()).collect();
    if !lost.is_empty() {
        return Err(format!("other snapshots are gone too: {}", lost.join(", ")));
    }
    if after.iter().any(|s| s.name == name) {
        return Err(format!("{} is still there", name));
    }
    Ok(())
}

/// After a create: one more, carrying the comment.
pub fn created(before: &[Snapshot], after: &[Snapshot], comment: &str) -> Option<Snapshot> {
    after.iter().find(|s| !before.contains(s) && s.description.contains(comment.trim())).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMESHIFT: &str = "Mode   : BTRFS\nStatus : OK\n3 snapshots, 80 GB free\n\nNum     Name                 Tags  Description\n------------------------------------------\n0    >  2026-01-01_09-00-00  O     Before alpha\n1    >  2026-01-02_09-00-00  D\n2    >  2026-01-03_09-00-00  O     beta\n";

    fn shot(name: &str, description: &str) -> Snapshot {
        Snapshot { name: name.into(), description: description.into() }
    }

    /// Both tools' listings are read, oldest first.
    #[test]
    fn listings_are_read() {
        let list = Tool::Timeshift.read_list(TIMESHIFT);
        assert_eq!(list, [shot("2026-01-01_09-00-00", "Before alpha"), shot("2026-01-02_09-00-00", ""), shot("2026-01-03_09-00-00", "beta")]);
        let snapper = "number,description\n0,current\n1,Before alpha\n2,\"beta, gamma\"\n";
        assert_eq!(Tool::Snapper.read_list(snapper), [shot("1", "Before alpha"), shot("2", "beta, gamma")]);
        assert!(!valid_name("--all") && !valid_name("a b") && !valid_name("*") && valid_name("2026-01-01_09-00-00"));
    }

    /// One named, older snapshot at a time; never the newest or the last.
    #[test]
    fn only_one_older_snapshot_is_deleted() {
        let list = Tool::Timeshift.read_list(TIMESHIFT);
        assert_eq!(refuse_delete(&list, "2026-01-01_09-00-00"), None);
        assert!(refuse_delete(&list, "2026-01-03_09-00-00").unwrap().contains("newest"));
        assert!(refuse_delete(&list, "2026-01-09_09-00-00").unwrap().contains("no snapshot"));
        assert!(refuse_delete(&list[..1], "2026-01-01_09-00-00").unwrap().contains("only"));
        assert_eq!(Tool::Timeshift.delete("alpha"), argv(&["timeshift", "--delete", "--snapshot", "alpha", "--scripted"]));
    }

    /// Afterwards, only that one is gone; anything else gone is said.
    #[test]
    fn a_delete_is_checked_afterwards() {
        let before = Tool::Timeshift.read_list(TIMESHIFT);
        assert!(deleted_only(&before, &before[1..], "2026-01-01_09-00-00").is_ok());
        assert!(deleted_only(&before, &before[2..], "2026-01-01_09-00-00").unwrap_err().contains("2026-01-02_09-00-00"));
        assert!(deleted_only(&before, &before, "2026-01-01_09-00-00").unwrap_err().contains("still there"));
        let mut after = before.clone();
        after.push(shot("2026-01-04_09-00-00", "Before gamma"));
        assert_eq!(created(&before, &after, "Before gamma").map(|s| s.name), Some("2026-01-04_09-00-00".into()));
        assert_eq!(created(&before, &before, "Before gamma"), None);
    }

    /// Snapshots are said by their date and time.
    #[test]
    fn snapshots_are_said_by_their_date() {
        assert_eq!(spoken(&shot("2026-01-01_09-00-00", "Before alpha")), "from 1 January 2026, 09:00 (\"Before alpha\")");
        assert_eq!(spoken(&shot("12", "")), "number 12");
    }
}