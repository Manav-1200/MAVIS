// mavis_core/src/memory/recall.rs
// Searchable long-term memory.
//
// Uses SQLite's built-in FTS5 rather than vector embeddings. The phase plan
// called for sentence-transformers + FAISS, which is three new dependencies
// and an ~80 MB model download; full-text search covers a large share of the
// same ground for none of that cost. If recall proves too literal in
// practice — missing "audio problem" when the memory says "microphone bug" —
// embeddings become a decision backed by evidence rather than an assumption.

#![allow(dead_code)]

use anyhow::Result;
use rusqlite::{params, Connection};
use std::path::Path;

/// Words too common to narrow a search, dropped before querying.
const STOPWORDS: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "were", "do", "did", "does", "what", "when",
    "where", "who", "how", "why", "i", "you", "me", "my", "your", "we", "it", "that",
    "this", "of", "to", "in", "on", "for", "and", "or", "about", "tell", "can", "with",
];

/// Importance of a fact the model chose to remember: above the recall line.
pub(crate) const FACT_IMPORTANCE: i64 = 9;

#[derive(Debug, Clone)]
pub struct Memory {
    pub text: String,
    pub role: String,
    pub timestamp: String,
    pub importance: i64,
}

pub struct RecallStore {
    conn: Connection,
}

impl RecallStore {
    pub fn new(db_path: &Path) -> Result<Self> {
        let conn = Connection::open(db_path)?;
        // Standalone FTS5 table rather than an external-content one: the
        // latter needs triggers to stay in sync with its base table, and
        // there's nothing here that a plain table gives us.
        conn.execute(
            "CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
                text,
                role UNINDEXED,
                timestamp UNINDEXED,
                importance UNINDEXED
            )",
            [],
        )?;
        Ok(Self { conn })
    }

    /// A fact about the user the model chose to keep, recalled later.
    pub fn remember(&self, fact: &str, timestamp: &str) -> Result<()> {
        let fact = fact.trim();
        if fact.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO memory_fts (text, role, timestamp, importance)
             VALUES (?1, 'user', ?2, ?3)",
            params![fact, timestamp, FACT_IMPORTANCE],
        )?;
        Ok(())
    }

    pub fn record(&self, role: &str, text: &str, timestamp: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        let importance = score_importance(role, text);
        // Nothing below 2 is worth storing — "yes", "open webby", and
        // other one-shot commands would just dilute later searches.
        if importance < 2 {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO memory_fts (text, role, timestamp, importance)
             VALUES (?1, ?2, ?3, ?4)",
            params![text, role, timestamp, importance],
        )?;
        Ok(())
    }

    /// Find memories relevant to what the user just said. Returns empty when
    /// nothing genuinely matches — recall should stay quiet rather than pad
    /// the prompt with loosely-related noise.
    ///
    /// Only the user's own words are recalled. MAVIS's replies are still
    /// stored (replay and consolidation need them), but feeding them back as
    /// context created a loop: a vague guess was recorded, later recalled,
    /// then treated as established fact, producing more of the same.
    /// Below this, a memory is conversation rather than knowledge, and
    /// putting it in a prompt is noise. `score_importance` gives 9 to
    /// something the user stated about themselves and 5 to ordinary talk,
    /// so this line is the difference between recalling "I'm working on
    /// the sentinel" and recalling an old command while answering an
    /// unrelated question. Everything is still stored; replay
    /// and the daily summaries read it all.
    const MIN_RECALL_IMPORTANCE: i64 = 8;

    pub fn recall(&self, query: &str, limit: usize) -> Result<Vec<Memory>> {
        let fts = match build_fts_query(query) {
            Some(q) => q,
            None => return Ok(Vec::new()),
        };

        let mut stmt = self.conn.prepare(
            "SELECT text, role, timestamp, importance
             FROM memory_fts
             WHERE memory_fts MATCH ?1 AND role = 'user' AND importance >= ?2
             ORDER BY rank
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![fts, Self::MIN_RECALL_IMPORTANCE, limit as i64], |row| {
            Ok(Memory {
                text: row.get(0)?,
                role: row.get(1)?,
                timestamp: row.get(2)?,
                importance: row.get(3)?,
            })
        })?;
        let found: Vec<Memory> = rows.collect::<Result<Vec<_>, _>>()?;

        // Drop anything that is essentially the sentence being answered.
        // Full-text search happily matches a past greeting to a new one, on
        // the words that matter least, and MAVIS then answers as though the
        // conversation were already under way.
        Ok(found
            .into_iter()
            .filter(|m| !nearly_the_same(&m.text, query))
            .collect())
    }

    /// Delete anything today's rules would no longer store.
    ///
    /// Questions don't count as memories — they are what the user asked,
    /// not what they told MAVIS — so any stored rows that break today's
    /// rules are removed, or they'd come back as answers to the same
    /// question. Runs at startup and is idempotent.
    pub fn purge_by_current_rules(&self) -> Result<usize> {
        let mut stmt = self.conn.prepare("SELECT rowid, role, text FROM memory_fts")?;
        let stale: Vec<i64> = stmt
            .query_map([], |row| {
                let rowid: i64 = row.get(0)?;
                let role: String = row.get(1)?;
                let text: String = row.get(2)?;
                Ok((rowid, role, text))
            })?
            .filter_map(|r| r.ok())
            .filter(|(_, role, text)| score_importance(role, text) < 2)
            .map(|(rowid, _, _)| rowid)
            .collect();

        for rowid in &stale {
            self.conn
                .execute("DELETE FROM memory_fts WHERE rowid = ?1", params![rowid])?;
        }
        Ok(stale.len())
    }

    pub fn count(&self) -> Result<i64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM memory_fts", [], |r| r.get(0))?;
        Ok(n)
    }

    /// Everything recorded between two RFC3339 timestamps, oldest first.
    /// Answers "what was I doing yesterday afternoon" — the data was always
    /// there, nothing ever read it back by time.
    pub fn recall_between(&self, start: &str, end: &str, limit: usize) -> Result<Vec<Memory>> {
        let mut stmt = self.conn.prepare(
            "SELECT text, role, timestamp, importance
             FROM memory_fts
             WHERE timestamp >= ?1 AND timestamp <= ?2
             ORDER BY timestamp ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![start, end, limit as i64], |row| {
            Ok(Memory {
                text: row.get(0)?,
                role: row.get(1)?,
                timestamp: row.get(2)?,
                importance: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.into())
    }

    /// Memories from a single day worth consolidating. Filters out the
    /// low-value chatter so the summary is built from things that mattered.
    pub fn memories_for_day(&self, date: &str, min_importance: i64) -> Result<Vec<Memory>> {
        let Some((start, end)) = day_bounds(date, &chrono::Local) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT text, role, timestamp, importance
             FROM memory_fts
             WHERE timestamp >= ?1 AND timestamp < ?2 AND importance >= ?3
             ORDER BY timestamp ASC",
        )?;
        let rows = stmt.query_map(params![start, end, min_importance], |row| {
            Ok(Memory {
                text: row.get(0)?,
                role: row.get(1)?,
                timestamp: row.get(2)?,
                importance: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.into())
    }

    /// Drop memories that have outlived their usefulness.
    ///
    /// Retention scales with importance rather than a flat 30 days: a stated
    /// preference is worth keeping indefinitely, while "what time is it"
    /// stops being useful almost immediately. Without this the store grows
    /// without bound and old chatter starts crowding real matches out of
    /// search results.
    pub fn purge_expired(&self) -> Result<usize> {
        let now = chrono::Utc::now();
        let cutoff = |days: i64| (now - chrono::Duration::days(days)).to_rfc3339();

        // (max importance for this bucket, retention in days)
        let policy = [
            (2, 7),   // MAVIS's own replies — context, not knowledge
            (4, 30),  // questions and passing remarks
            (7, 90),  // ordinary statements
                      // importance >= 8 (stated facts, preferences) never expires
        ];

        let mut removed = 0usize;
        for (max_importance, days) in policy {
            removed += self.conn.execute(
                "DELETE FROM memory_fts WHERE importance <= ?1 AND timestamp < ?2",
                params![max_importance, cutoff(days)],
            )?;
        }

        if removed > 0 {
            log::info!("RecallStore: purged {} expired memories", removed);
        }
        Ok(removed)
    }
}

/// Turn arbitrary speech into a valid FTS5 MATCH expression.
///
/// This has to be defensive: FTS5 has its own query syntax, and characters
/// that routinely appear in transcribed speech (quotes, hyphens, colons,
/// asterisks) are operators there. Rather than escape them, extract plain
/// alphanumeric terms and OR them together.
pub fn build_fts_query(raw: &str) -> Option<String> {
    let terms: Vec<String> = raw
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() > 2 && !STOPWORDS.contains(w))
        .take(8)
        .map(|w| format!("\"{}\"", w))
        .collect();

    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" OR "))
    }
}

/// Do two utterances say the same thing? Word overlap both ways, so a
/// long memory isn't judged similar just because it contains the short
/// sentence's words.
fn nearly_the_same(a: &str, b: &str) -> bool {
    let words = |s: &str| -> std::collections::HashSet<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2)
            .map(|w| w.to_string())
            .collect()
    };
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() {
        return false;
    }
    let shared = wa.intersection(&wb).count() as f32;
    shared / wa.len().min(wb.len()) as f32 >= 0.7
}

/// Rate how worth remembering an utterance is, 1-10.
///
/// Deliberately a heuristic and not an LLM call. The phase plan specified
/// "lightweight LLM call rates memory importance", but the model is already
/// the latency bottleneck, and adding a round trip after every interaction
/// to score it would be felt on every single exchange.
fn score_importance(role: &str, text: &str) -> i64 {
    let t = text.to_lowercase();

    if role != "user" {
        return 2;
    }

    // What's worth keeping about the user is the model's call: it uses
    // `remember`, which stores at FACT_IMPORTANCE. Here only the shape.
    let is_question = text.trim_end().ends_with('?');
    // A question is not a memory: recalled, it is noise in the prompt and
    // competes with the answer. Below the threshold, so it isn't stored.
    if is_question {
        return 1;
    }

    if t.split_whitespace().count() <= 3 {
        return 1;
    }

    5
}/// A day on the user's own clock as the UTC times memories are stored in:
/// its local midnight, and the next one. A day in UTC would start hours
/// early or late wherever the user lives.
pub fn day_bounds<Tz: chrono::TimeZone>(date: &str, zone: &Tz) -> Option<(String, String)> {
    let day = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let midnight = |d: chrono::NaiveDate| {
        d.and_hms_opt(0, 0, 0)?.and_local_timezone(zone.clone()).earliest().map(|t| t.with_timezone(&chrono::Utc).to_rfc3339())
    };
    Some((midnight(day)?, midnight(day.succ_opt()?)?))
}


#[cfg(test)]
mod tests {
    use super::*;

    /// A day is the user's own: at UTC+5:45, 24 December starts at 18:15 UTC
    /// the day before, and a memory from 01:00 local that morning is in it.
    #[test]
    fn a_day_is_on_the_users_clock() {
        let zone = chrono::FixedOffset::east_opt(5 * 3600 + 45 * 60).unwrap();
        let (start, end) = day_bounds("2026-12-24", &zone).unwrap();
        assert_eq!((start.as_str(), end.as_str()), ("2026-12-23T18:15:00+00:00", "2026-12-24T18:15:00+00:00"));
        let early = "2026-12-23T19:15:00.250+00:00";
        assert!(early >= start.as_str() && early < end.as_str());
        assert!(day_bounds("not a day", &zone).is_none());
    }
}