// mavis_core/src/planner.rs
use crate::context_snapshot::{AppEntry, WindowInfo};
use crate::event_bus::EventBus;
use crate::memory::entities::{EntityKind, EntityStore};
use crate::memory::long_term::LongTermMemory;
use crate::memory::recall::RecallStore;
use crate::memory::working::WorkingMemory;
use crate::models::event::{Event, EventType};
use crate::safety::SharedAwaiting;
use crate::oversight::speech;
use crate::oversight::store::SentinelStore;
use log::{info, warn};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

// Phase 6 privacy gate: each context source is off by default and must be
// explicitly opted into. This is the specific gate Phase 6 itself asks for —
// not the fuller 5-tier system Phase 8 builds later.
/// A context source's switch: `[context] <key>` in config.toml, or its
/// MAVIS_CONTEXT_* variable for one run.
fn context_source_enabled(env_var: &str) -> bool {
    let key = env_var.trim_start_matches("MAVIS_CONTEXT_").to_lowercase();
    crate::listen::switched_on(env_var, "context", &key)
}

// Common code file extensions: a window title naming one of these names
// the file being worked on.
const CODE_EXTENSIONS: &[&str] = &[
    ".rs", ".py", ".js", ".ts", ".jsx", ".tsx", ".go", ".java", ".c", ".cpp", ".h",
    ".rb", ".php", ".html", ".css", ".json", ".toml", ".yaml", ".yml", ".md",
    ".sh", ".lua", ".swift", ".kt", ".cs", ".sql",
];

fn find_filename_in_title(title: &str) -> Option<&str> {
    title.split_whitespace().find(|word| CODE_EXTENSIONS.iter().any(|ext| word.ends_with(ext)))
}

// Terminals set their title to the running command, which may start with
// VAR=value assignments. Strip them so the command itself survives:
// "cargo run", not the environment in front of it.
fn strip_env_prefix(title: &str) -> &str {
    let mut rest = title.trim_start();
    loop {
        let token = match rest.split_whitespace().next() {
            Some(t) => t,
            None => return rest,
        };
        let (key, has_eq) = match token.split_once('=') {
            Some((k, _)) => (k, true),
            None => (token, false),
        };
        let is_env_assignment = has_eq
            && !key.is_empty()
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && key.chars().all(|c| !c.is_ascii_lowercase());
        if !is_env_assignment {
            return rest;
        }
        match rest[token.len()..].trim_start() {
            "" => return rest, // nothing after the assignment; keep as-is
            r => rest = r,
        }
    }
}

/// The focused window as plain facts. Nothing here knows an app by name:
/// a terminal's title is its command and an editor's title names its file,
/// so the model reads them the way a person glancing at the screen would.
fn describe_active_window(window: &WindowInfo) -> String {
    let title = without_redirection(strip_env_prefix(&window.window_title)).trim();
    let mut line = if title.is_empty() {
        format!("The focused window is {}.", window.app_name)
    } else {
        format!("The focused window is {} — \"{}\".", window.app_name, title)
    };
    if let Some(file) = find_filename_in_title(title) {
        line.push_str(&format!(" Its title names the file {}.", file));
    }
    line
}

/// A command title up to its first redirection: "cargo run 2>&1 | tee
/// log" is "cargo run". Read aloud, the rest was symbols.
fn without_redirection(title: &str) -> &str {
    let is_redirect = |t: &str| {
        matches!(t, "&&" | "||" | ";" | "&>" | ">" | ">>")
            || t.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with('>')
    };
    let mut end = title.len();
    let mut at = 0;
    for token in title.split_whitespace() {
        let start = at + title[at..].find(token).unwrap_or(0);
        if is_redirect(token) {
            end = start;
            break;
        }
        at = start + token.len();
    }
    &title[..end]
}

/// Every open window, counted here rather than by the model, which miscounts
/// lists. Workspaces are the numbers the user sees.
fn describe_open_windows(windows: &[WindowInfo], current: Option<u64>) -> Option<String> {
    let mut apps: Vec<(String, usize, Vec<u64>)> = Vec::new();
    for w in windows {
        if w.app_name.is_empty() || w.app_name == "unknown" {
            continue;
        }
        let at = match apps.iter().position(|(name, _, _)| *name == w.app_name) {
            Some(i) => i,
            None => {
                apps.push((w.app_name.clone(), 0, Vec::new()));
                apps.len() - 1
            }
        };
        apps[at].1 += 1;
        if let Some(ws) = w.workspace_id {
            if !apps[at].2.contains(&ws) {
                apps[at].2.push(ws);
            }
        }
    }
    if apps.is_empty() {
        return None;
    }
    apps.sort_by(|a, b| a.0.cmp(&b.0));

    let listed: Vec<String> = apps
        .iter()
        .map(|(name, count, spaces)| {
            let mut notes = Vec::new();
            if *count > 1 {
                notes.push(format!("{} windows", count));
            }
            match spaces.len() {
                0 => {}
                1 => notes.push(format!("workspace {}", spaces[0])),
                _ => notes.push(format!("workspaces {}", join_numbers(spaces))),
            }
            if notes.is_empty() {
                name.clone()
            } else {
                format!("{} ({})", name, notes.join(", "))
            }
        })
        .collect();
    // Windows and apps are counted separately; the model confuses the two.
    let total: usize = apps.iter().map(|(_, count, _)| count).sum();
    let mut parts = vec![format!(
        "{} {} open, from {} {}: {}.",
        total,
        if total == 1 { "window is" } else { "windows are" },
        apps.len(),
        if apps.len() == 1 { "application" } else { "applications" },
        listed.join("; ")
    )];

    let mut used: Vec<u64> = apps.iter().flat_map(|(_, _, s)| s.iter().copied()).collect();
    used.sort_unstable();
    used.dedup();
    if !used.is_empty() {
        parts.push(format!(
            "Windows are on {} {}: {}.",
            used.len(),
            if used.len() == 1 { "workspace" } else { "workspaces" },
            join_numbers(&used)
        ));
    }
    if let Some(ws) = current {
        parts.push(format!("The user is on workspace {}.", ws));
    }
    Some(parts.join(" "))
}

fn join_numbers(numbers: &[u64]) -> String {
    let mut sorted = numbers.to_vec();
    sorted.sort_unstable();
    let words: Vec<String> = sorted.iter().map(|n| n.to_string()).collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {}", rest.join(", "), last),
        _ => words.join(""),
    }
}

// ---------------------------------------------------------------------
// Apps and windows named in what was said
// ---------------------------------------------------------------------
// The model picks the action; these find the app or window it names, and
// every plan, a command included, passes the permission gate before it runs.

/// Normalise for matching: lowercase, keep only alphanumerics and spaces.
/// "Code - OSS" and "code oss" should compare equal.
fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Find the app the user asked for, tolerant of how people actually speak.
/// Tries progressively looser matches; returns None rather than guessing,
/// so "open my heart" falls through to the LLM instead of failing to spawn.
fn find_app<'a>(spoken: &str, apps: &'a [AppEntry]) -> Option<&'a AppEntry> {
    let s = normalize(spoken);
    if s.is_empty() {
        return None;
    }

    // Exact application name.
    if let Some(a) = apps.iter().find(|a| normalize(&a.name) == s) {
        return Some(a);
    }
    // Exact binary name — "code-oss" as spoken. Several entries can share
    // one binary ("filey" is also Bulk Rename, `filey --bulk-rename`):
    // the one named after it wins, then the one with the fewest arguments.
    if let Some(a) = apps
        .iter()
        .filter(|a| {
            a.exec
                .split_whitespace()
                .next()
                .and_then(|b| b.rsplit('/').next())
                .is_some_and(|b| normalize(b) == s)
        })
        .min_by_key(|a| {
            let named = normalize(&a.name).split_whitespace().any(|w| w == s);
            let args = a.exec.split_whitespace().skip(1).filter(|x| !x.starts_with('%')).count();
            (!named, args)
        })
    {
        return Some(a);
    }
    // Name begins with what was said — "code" finds "Code - OSS".
    if let Some(a) = apps.iter().find(|a| normalize(&a.name).starts_with(&s)) {
        return Some(a);
    }
    // Every spoken word appears in the name — "notes" finds "Quick Notes".
    let words: Vec<&str> = s.split_whitespace().collect();
    if let Some(a) = apps.iter().find(|a| {
        let n = normalize(&a.name);
        words.iter().all(|w| n.contains(w))
    }) {
        return Some(a);
    }

    // The app's name appears in what was said — "open webby browser"
    // finds Webby, "open the code editor" doesn't find anything unless
    // an app is actually called that. People add words the launcher entry
    // doesn't have ("browser", "please", "for me"), and the previous rules
    // all required the opposite: that every spoken word be in the name.
    // The longest match wins, so "visual studio code" beats "code".
    let padded = format!(" {} ", s);
    if let Some(a) = apps
        .iter()
        .filter(|a| {
            let n = normalize(&a.name);
            !n.is_empty() && n.len() >= 3 && padded.contains(&format!(" {} ", n))
        })
        .max_by_key(|a| normalize(&a.name).len())
    {
        return Some(a);
    }
    None
}

/// `find_app`, then a near miss — for "open" and "close" only, where the
/// whole target is meant to be an app name.
fn find_named_app<'a>(spoken: &str, apps: &'a [AppEntry]) -> Option<&'a AppEntry> {
    find_app(spoken, apps).or_else(|| misheard_app(&normalize(spoken), apps))
}

/// Apps whose kind the words name: "terminal", "the browser", "video
/// player". From GenericName and Categories, so no app names are needed.
fn apps_of_kind<'a>(spoken: &str, apps: &'a [AppEntry]) -> Vec<&'a AppEntry> {
    const FILLER: &[&str] = &["the", "a", "my", "app", "application", "program", "window"];
    let words: Vec<String> = normalize(spoken)
        .split_whitespace()
        .filter(|w| !FILLER.contains(w))
        .map(String::from)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    apps.iter()
        .filter(|a| words.iter().all(|w| a.kinds.iter().any(|k| k == w)))
        .collect()
}

/// The fact that several apps fit, for MAVIS to ask which.
fn which_one(names: &[String]) -> String {
    let names: Vec<&str> = names.iter().take(3).map(String::as_str).collect();
    format!("Nothing was done: more than one app fits ({}). Ask which one they mean.", names.join(", "))
}

/// A one-word name Whisper got slightly wrong: "tuner" for Filey. Matched
/// against each word of the app's name and its binary; only a single
/// closest app counts, so two near names give nothing rather than a guess.
fn misheard_app<'a>(spoken: &str, apps: &'a [AppEntry]) -> Option<&'a AppEntry> {
    if spoken.contains(' ') || spoken.len() < 4 {
        return None;
    }
    let near = |w: &str| {
        // One letter off for short names, two for longer ones.
        let allowed = if w.len().max(spoken.len()) >= 6 { 2 } else { 1 };
        let d = edit_distance(spoken, w);
        (w.len() >= 4 && d <= allowed).then_some(d)
    };
    // Ranked by distance, then a match on the name over one on the binary
    // only: "Bulk Rename" shares Filey's binary and would otherwise tie.
    let mut best: Option<((usize, bool), &AppEntry)> = None;
    let mut tied = false;
    for app in apps {
        let binary = crate::util::split_command_line(&app.exec)
            .into_iter()
            .next()
            .map(|b| normalize(b.rsplit('/').next().unwrap_or(&b)))
            .unwrap_or_default();
        let by_name = normalize(&app.name).split_whitespace().filter_map(near).min();
        let distance = match (by_name, near(&binary)) {
            (Some(n), Some(b)) if b < n => (b, true),
            (Some(n), _) => (n, false),
            (None, Some(b)) => (b, true),
            (None, None) => continue,
        };
        match best {
            Some((d, a)) if d == distance && a.name != app.name => tied = true,
            Some((d, _)) if d <= distance => {}
            _ => {
                best = Some((distance, app));
                tied = false;
            }
        }
    }
    if tied {
        return None;
    }
    best.map(|(_, a)| a)
}

/// Strip a leading address to MAVIS so "MAVIS, open webby" matches the
/// same as "open webby".
///
/// Uses `get(..n)` rather than `[..n]`: indexing by byte panics inside a
/// multi-byte character ("ééé mavis"), and speech is often not ASCII. A
/// panic here would end the planner's task silently. `get` gives None on a
/// non-boundary, which rightly means "this prefix doesn't match here".
fn strip_address(text: &str) -> &str {
    let t = text.trim_start();
    for prefix in ["hey mavis", "ok mavis", "okay mavis", "mavis"] {
        let matches_prefix = t
            .get(..prefix.len())
            .map(|head| head.eq_ignore_ascii_case(prefix))
            .unwrap_or(false);
        // A whole word: "mavisalpha" isn't the name.
        let word_ends = t.get(prefix.len()..).and_then(|rest| rest.chars().next()).is_none_or(|c| !c.is_alphanumeric());
        if matches_prefix && word_ends {
            // Safe: the `get` above proved prefix.len() is a boundary.
            return t[prefix.len()..].trim_start_matches([',', ' ', '.', '?', '!']);
        }
    }
    // Speech recognition often mishears the name. A first word that sounds
    // like it counts when punctuation sets it off, as someone addressed is
    // written; so does "Maybe it's", Parakeet's way of writing "Mavis" said alone.
    if let Some(end) = t.find([',', '.', '!', '?']) {
        if is_misheard_name(&t[..end]) {
            return t[end..].trim_start_matches([',', ' ', '.', '!', '?']);
        }
    }
    let alone = t.trim_end_matches([',', ' ', '.', '!', '?']);
    if MISHEARD_ALONE.iter().any(|p| alone.eq_ignore_ascii_case(p)) {
        return "";
    }
    t
}

/// The name said on its own, as speech recognition writes it.
const MISHEARD_ALONE: &[&str] = &["maybe it's", "maybe its", "maybe is", "may this"];

/// Whether MAVIS is named anywhere in what was said ("…, Mavis?"), or
/// addressed at the start by a mishearing of its name.
/// The request without its name said in passing: "how many are pending,
/// Mavis?" was answered as "pending for Mavis". "The MAVIS project" keeps it.
fn without_name(text: &str) -> String {
    let mut kept: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let mark = word.chars().last().filter(|c| matches!(c, '?' | '.' | '!' | ','));
        // Set off by a comma, it's who it's said to ("open alpha, Mavis.");
        // without one it may be what's meant ("can you open Mavis?").
        let set_off = kept.last().is_some_and(|w| w.ends_with(','));
        if (bare.eq_ignore_ascii_case("mavis") || is_misheard_name(bare)) && mark.is_some() && set_off {
            // Its question mark or full stop goes on the word before.
            if let (Some(last), Some(m)) = (kept.last_mut(), mark.filter(|m| *m != ',')) {
                *last = format!("{}{}", last.trim_end_matches([',', ';']), m);
            }
            continue;
        }
        kept.push(word.to_string());
    }
    if kept.is_empty() { text.to_string() } else { kept.join(" ") }
}

pub fn says_name(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case("mavis"))
        || name_in_unspaced(text)
        || strip_address(text).len() != text.trim_start().len()
        || without_name(text) != text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "Stop", said on its own ("would you stop?", "Mavis, stop it", "shut
/// up"): handled at once, without the model. The one request that must
/// work however busy MAVIS is; waiting for the model, a stop could come
/// after the reply it was meant to stop. Anything more ("stop the music")
/// goes to the model as usual.
/// "Stop" in other languages, said on its own (with the name or not).
const STOP_ELSEWHERE: &[&str] = &[
    // Spanish, French, German, Italian, Portuguese, Dutch, Turkish
    "para", "basta", "detente", "cállate", "ya basta", "arrête", "arrêtez", "tais-toi", "ça suffit", "stopp",
    "halt", "hör auf", "aufhören", "genug", "fermati", "smettila", "pare", "chega", "hou op", "genoeg", "dur",
    "yeter",
    // Russian, Hindi, Nepali (and as they're often written in Latin letters)
    "стоп", "хватит", "замолчи", "रुको", "रुक जाओ", "बस", "बस करो", "बंद करो", "चुप", "रोक", "रोक्नुहोस्",
    "पुग्यो", "चुप लाग", "ruko", "bas", "bas karo", "chup", "roka",
    // Japanese, Chinese, Korean, Arabic
    "やめて", "止めて", "ストップ", "停", "停止", "别说了", "够了", "그만", "멈춰", "توقف", "كفى", "اسكت",
];

/// Letters and digits only, in lower case: "Ça suffit !" and "ça suffit"
/// read the same, in any script.
fn squeezed(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub fn is_stop(text: &str) -> bool {
    let unnamed: Vec<&str> = text
        .split_whitespace()
        .filter(|w| {
            let bare = w.trim_matches(|c: char| !c.is_alphanumeric());
            !bare.eq_ignore_ascii_case("mavis") && !name_in_other_script(bare)
        })
        .collect();
    let said = squeezed(&unnamed.join(" "));
    if !said.is_empty() && STOP_ELSEWHERE.iter().any(|stop| squeezed(stop) == said) {
        return true;
    }
    english_stop(text)
}

fn english_stop(text: &str) -> bool {
    const FILLER: &[&str] = &[
        "mavis", "please", "just", "now", "ok", "okay", "hey", "oh", "um", "uh", "would", "could", "can", "will",
        "you", "right", "already", "all", "of",
    ];
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase().replace('’', "'"))
        .collect();
    let rest: Vec<&str> = words.iter().map(String::as_str).filter(|w| !FILLER.contains(w)).collect();
    matches!(
        rest.as_slice(),
        ["stop"]
            | ["stop", "it" | "that" | "talking" | "everything" | "this"]
            | ["shut", "up"]
            | ["be", "quiet"]
            | ["quiet"]
            | ["cancel"]
            | ["cancel", "it" | "that" | "everything"]
            | ["enough"]
            | ["that's", "enough"]
    )
}

/// A word heard where its name was said: one letter off ("Mavus"), or its
/// sound with its consonants misheard, as speech recognition writes it:
/// m, b or v, then "a", ending in "s", five or six letters; or its
/// consonants alone ("Mahabas", "Mohabius", "Navis").
/// Only ever counted where it's set off as who's being spoken to.
fn is_misheard_name(word: &str) -> bool {
    if name_in_other_script(word.trim()) {
        return true;
    }
    let w = word.trim().to_lowercase();
    if !(4..=8).contains(&w.len()) || !w.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    let sounds_like = (5..=6).contains(&w.len())
        && matches!(w.as_bytes()[0], b'm' | b'b' | b'v')
        && w.as_bytes()[1] == b'a'
        && w.ends_with('s');
    let same_consonants = w.len() >= 5 && name_consonants(&w) == "mvs" && !SOUNDS_LIKE_NAME.contains(&w.as_str());
    (w.len() <= 6 && edit_distance(&w, "mavis") <= 1) || sounds_like || same_consonants
}

/// Real words with the name's consonants: said set off, they're still words.
const SOUNDS_LIKE_NAME: &[&str] = &["moves", "movies", "maybes", "navies", "naves", "novas", "mauves"];

/// A word's consonants as they sound, first letter n heard as m and b, w
/// or f as v, h and vowels left out, a doubled one once: "mahabas" is "mvs".
fn name_consonants(word: &str) -> String {
    let mut out = String::new();
    for (i, c) in word.chars().enumerate() {
        let c = match c {
            'n' if i == 0 => 'm',
            'b' | 'w' | 'f' => 'v',
            c => c,
        };
        if !"aeiouyh".contains(c) && !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

/// "Mavis" written in another script, as speech recognition writes it in
/// that language (मेभिस, Мавис, メイビス, 梅维斯): read in Latin letters,
/// its consonants are m, v (or b, w, f) and s.
fn name_in_other_script(word: &str) -> bool {
    if word.is_empty() || word.is_ascii() {
        return false;
    }
    // "sh", "ch" and "zh" are sounds of their own, not an s.
    let latin = any_ascii::any_ascii(word).to_lowercase().replace("sh", "x").replace("ch", "x").replace("zh", "x");
    let sounds: String = latin
        .chars()
        .filter(|c| c.is_ascii_alphabetic() && !"aeiouyh".contains(*c))
        .map(|c| match c {
            'b' | 'w' | 'f' => 'v',
            'z' => 's',
            c => c,
        })
        .collect();
    sounds == "mvs"
}

/// Its name anywhere in another script, including those written without
/// spaces (Japanese, Chinese, Thai), where it's looked for inside each run.
fn name_in_unspaced(text: &str) -> bool {
    let unspaced = |c: char| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{0e00}'..='\u{0e7f}');
    text.split(|c: char| !c.is_alphanumeric() || c.is_ascii()).filter(|run| !run.is_empty()).any(|run| {
        let chars: Vec<char> = run.chars().collect();
        if !chars.iter().any(|c| unspaced(*c)) {
            return name_in_other_script(run);
        }
        (0..chars.len()).any(|i| (2..=4).any(|n| i + n <= chars.len() && name_in_other_script(&chars[i..i + n].iter().collect::<String>())))
    })
}

/// Levenshtein distance; inputs here are a single short word.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let cur = row[j + 1];
            row[j + 1] = if ca == b[j] { prev } else { 1 + prev.min(cur).min(row[j]) };
            prev = cur;
        }
    }
    row[b.len()]
}

/// Lines waiting before they are folded into the summary.
const SUMMARISE_AT: usize = 8;

/// Commands one request may run before MAVIS has to answer.
const MAX_STEPS: usize = 3;
/// How many of the user's requests count as just said, for an app or site
/// the model names ("open Firefox" … "try again").
const HEARD_TURNS: usize = 3;
/// Steps a task (a request that needs commands) may take before MAVIS
/// stops and says what's done and what's left.
const TASK_STEPS: usize = 12;
/// How much of a task's history the work model is shown: the latest steps,
/// so a long task still fits its context.
const TASK_NOTE_BYTES: usize = 3000;
/// How long the next part of a request waits for a just-launched app's
/// window (the window list is read every two seconds).
const WINDOW_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// How long after the user last spoke to MAVIS they're still talking with it.
const CONVERSATION_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// How long after MAVIS was talked over a "stop" means that, not the music.
const STOPPED_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// How much of a command's output the model is given.
const COMMAND_OUTPUT_BYTES: usize = 1500;

/// How much of it stays in the conversation afterwards.
const RESULT_BYTES: usize = 300;

/// What this computer is, for choosing commands that fit it: the system,
/// and which of the usual tools are installed.
/// The system's time zone ("Asia/Kathmandu"): a first idea of where they
/// are, with nothing fetched.
fn time_zone() -> Option<String> {
    static ZONE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ZONE.get_or_init(|| {
        let from_env = std::env::var("TZ").ok().map(|z| z.trim_start_matches(':').to_string());
        let from_link = std::fs::read_link("/etc/localtime")
            .ok()
            .and_then(|p| p.to_str().and_then(|p| p.split_once("zoneinfo/").map(|(_, z)| z.to_string())));
        from_env.filter(|z| z.contains('/')).or(from_link)
    })
    .clone()
}

fn system_profile() -> Option<String> {
    static PROFILE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    PROFILE
        .get_or_init(|| {
            let os = std::fs::read_to_string("/etc/os-release").ok().and_then(|text| {
                text.lines()
                    .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                    .map(|v| v.trim_matches('"').to_string())
            });
            let path = std::env::var("PATH").unwrap_or_default();
            let installed = |tool: &str| std::env::split_paths(&path).any(|dir| dir.join(tool).is_file());
            let tools: Vec<&str> = [
                "wpctl", "pactl", "brightnessctl", "busctl", "nmcli", "bluetoothctl", "pacman", "apt", "dnf",
                "flatpak", "systemctl", "upower", "sensors", "nvidia-smi", "checkupdates", "paru", "yay", "timeshift",
            ]
            .into_iter()
            .filter(|tool| installed(tool))
            .collect();
            let os = os?;
            // pacman -Qu without a sync said "no updates" with updates out.
            let updates = if tools.contains(&"checkupdates") {
                " pacman -Qu only knows updates from the last sync; checkupdates looks for new ones."
            } else {
                ""
            };
            // Which command answers what, where it isn't obvious: the model
            // picked commands that answer something else.
            let mut hints = String::new();
            if tools.contains(&"pacman") {
                hints.push_str(" pacman -Qm lists packages not from the official repositories (the AUR); pacman -Qk checks installed packages have all their files.");
                hints.push_str(" Which package a program comes from: pacman -Qo <program>; what a package is: pacman -Qi <package>.");
            } else if tools.contains(&"apt") {
                hints.push_str(" Which package a program comes from: dpkg -S /usr/bin/<program>; what a package is: apt show <package>.");
            } else if tools.contains(&"dnf") {
                hints.push_str(" Which package a program comes from: rpm -qf /usr/bin/<program>; what a package is: dnf info <package>.");
            }
            // Its folders under /run are the whole drive, the running system included.
            if tools.contains(&"timeshift") {
                hints.push_str(" Snapshots are handled only with timeshift itself: sudo timeshift --list to see them, sudo timeshift --create to make one. Deleting or restoring one is theirs to do in Timeshift; never touch its folders under /run.");
            }
            if tools.contains(&"nvidia-smi") {
                hints.push_str(" nvidia-smi shows what the graphics card is doing and its memory.");
            }
            // "Tools installed: pacman, …" was read back as a list of packages.
            Some(format!(
                "This computer runs {}. Commands available for run_command: {}.{}{}",
                os,
                tools.join(", "),
                updates,
                hints
            ))
        })
        .clone()
}

/// Turns of the conversation given to the model as turns (user and MAVIS
/// each count one); earlier ones go in as short notes.
const RECENT_TURNS: usize = 8;

/// What came before the recent turns: the model's summary, then the lines
/// not yet folded into it.
fn earlier_in_conversation(summary: &str, waiting: &[String]) -> Option<String> {
    let mut parts = Vec::new();
    if !summary.trim().is_empty() {
        parts.push(summary.trim().to_string());
    }
    if !waiting.is_empty() {
        parts.push(format!("Then: {}", waiting.join(" / ")));
    }
    (!parts.is_empty()).then(|| format!("Earlier in this conversation: {}", parts.join(" ")))
}

/// "tube.test", "docs.rs/serde": one word, a dot, letters after it.
/// What a search sent online must never carry: the network and devices'
/// names, this computer's name, the user's login name.
fn private_words(state: &crate::system::state::State) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    words.extend(state.wifi_name.clone());
    if let Some((_, devices)) = &state.bluetooth {
        words.extend(devices.iter().cloned());
    }
    words.extend(state.paired.iter().cloned());
    words.extend(std::fs::read_to_string("/etc/hostname").ok().map(|h| h.trim().to_string()));
    words.extend(std::env::var("USER").ok());
    words.retain(|w| w.chars().filter(|c| c.is_alphanumeric()).count() >= 3);
    words
}

/// A search with those taken out, and anything that looks like a path.
fn without_private(query: &str, private: &[String]) -> String {
    let mut out = query.to_string();
    for word in private {
        // ASCII case only: it keeps byte positions the same in both.
        let lower = out.to_ascii_lowercase();
        let target = word.to_ascii_lowercase();
        let mut kept = String::new();
        let mut from = 0;
        while let Some(at) = lower[from..].find(&target).map(|i| i + from) {
            kept.push_str(&out[from..at]);
            from = at + target.len();
        }
        kept.push_str(&out[from..]);
        out = kept;
    }
    let cleaned: Vec<&str> = out.split_whitespace().filter(|w| !w.contains('/') && !w.starts_with('~')).collect();
    let cleaned = cleaned.join(" ");
    if cleaned != query.split_whitespace().collect::<Vec<_>>().join(" ") {
        info!("Planner: kept details of this computer out of an online search");
    }
    cleaned
}

fn looks_like_domain(target: &str) -> bool {
    let host = target.split('/').next().unwrap_or("");
    !target.contains(' ')
        && host.rsplit_once('.').is_some_and(|(name, tld)| {
            !name.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
        })
}

/// The window, named after its installed app where one owns it.
fn with_app_name(w: &WindowInfo, apps: &[AppEntry]) -> WindowInfo {
    let mut w = w.clone();
    let words = window_app_words(&w.app_name);
    // Filey's binary is also Bulk Rename's: the one named like the window wins.
    let owner = apps.iter().filter(|a| app_owns(Some(a), "", &w)).min_by_key(|a| {
        let named = normalize(&a.name).split_whitespace().any(|n| words.split(' ').any(|x| x == n));
        (!named, a.exec.split_whitespace().count())
    });
    if let Some(app) = owner {
        w.app_name = app.name.clone();
    }
    w
}

/// Whether window `w` belongs to `app` (or, with no app, to the words).
fn app_owns(app: Option<&AppEntry>, words: &str, w: &WindowInfo) -> bool {
    let window_words = window_app_words(&w.app_name);
    match app {
        // The window's app id is the app's desktop id or its window class:
        // the desktop's own way of saying which app a window is.
        Some(a) if [&a.id, &a.window_class].iter().any(|k| !k.is_empty() && k.eq_ignore_ascii_case(&w.app_name)) => true,
        Some(a) => {
            let binary = crate::util::split_command_line(&a.exec)
                .into_iter()
                .next()
                .map(|b| normalize(b.rsplit('/').next().unwrap_or(&b)))
                .unwrap_or_default();
            let compact_name: String = normalize(&a.name).split_whitespace().collect();
            let first_word = window_words.split(' ').next().unwrap_or_default();
            (!binary.is_empty() && (window_words == binary || window_words.split(' ').any(|w| w == binary)))
                || window_words == normalize(&a.name)
                || (!compact_name.is_empty() && first_word == compact_name)
        }
        None => window_words == normalize(words),
    }
}

/// Everything a plan says aloud, whether it's one action or a list.
pub(crate) fn plan_says(plan: &serde_json::Value) -> String {
    let actions = plan.as_array().cloned().unwrap_or_else(|| vec![plan.clone()]);
    actions
        .iter()
        .filter(|a| a.get("type").and_then(|t| t.as_str()) == Some("say"))
        .filter_map(|a| a.get("text").and_then(|t| t.as_str()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A turn of MAVIS's as the model wrote it: the tool call it made, or
/// what it said.
fn mavis_turn(payload: &serde_json::Value) -> String {
    match payload["did"].as_str() {
        Some(did) => did.to_string(),
        None => payload.get("plan").map(plan_says).unwrap_or_default(),
    }
}

/// The plan with what happened told at its end, once everything before it
/// has worked: a note when something didn't go as asked, or that it was
/// done. The model says it in its own words.
fn with_tell(plan: serde_json::Value, line: &str) -> serde_json::Value {
    let mut actions = plan.as_array().cloned().unwrap_or_else(|| vec![plan]);
    let notes: Vec<String> = actions
        .iter()
        .filter(|a| a["type"] == "note")
        .filter_map(|a| a["text"].as_str().map(String::from))
        .collect();
    actions.retain(|a| a["type"] != "note");
    // Undo's and a command's results are told once they're known.
    if actions.iter().any(|a| a["type"] == "undo" || a["type"] == "shell") {
        return serde_json::Value::Array(actions);
    }
    let fact = if notes.is_empty() { done(line) } else { notes.join(" ") };
    let tell = serde_json::json!({"type": "tell", "fact": fact});
    // Ending the session: told first, since nothing is heard after.
    let ends_session =
        actions.iter().any(|a| matches!(a["op"].as_str(), Some("lock" | "logout" | "suspend" | "poweroff" | "reboot")));
    if ends_session {
        actions.insert(0, tell);
    } else {
        actions.push(tell);
    }
    serde_json::Value::Array(actions)
}

/// A part of a request waiting for an app's window: the app, the part
/// (as read and as written), and when to stop waiting.
type WaitingStep = (String, (String, String), std::time::Instant);

/// A command that only root can run gets the desktop's password prompt
/// (`pkexec`) up front: run without it, "update my system" failed, and was
/// asked about a second time with `sudo`.
/// Why a change isn't made partway through a job before the plan is agreed.
const PLAN_FIRST: &str = "Nothing ran: before changing anything in this job, call plan with what you'll do, step by step, naming exactly what you'll change, for them to agree to.";

/// How an agreed plan comes back from the gate.
pub const AGREED: &str = "They agreed to this plan, so carry it out step by step: ";

/// Why a root command isn't run after a step of the same request failed.
const NO_ROOT_SERVICE: &str = "Nothing ran: changing packages and snapshots needs MAVIS's root service, which isn't installed. Tell them `bash scripts/install.sh --root-service` installs it.";

/// Timeshift's own app, opened after a snapshot is made or deleted. Snapper
/// has no app of its own: the terminal is where it's seen.
fn snapshot_app(tool: Option<crate::privileged::snapshots::Tool>, apps: &[AppEntry]) -> Option<serde_json::Value> {
    if tool != Some(crate::privileged::snapshots::Tool::Timeshift) {
        return None;
    }
    let app = apps.iter().find(|a| {
        let exec = crate::util::split_command_line(&a.exec);
        exec.first().is_some_and(|p| p.rsplit('/').next().unwrap_or(p).starts_with("timeshift"))
    })?;
    let mut parts = crate::util::split_command_line(&app.exec).into_iter();
    Some(serde_json::json!({"type": "app", "target": parts.next()?, "args": parts.collect::<Vec<_>>()}))
}

/// The terminal a change is shown in: one that's open, then the desktop's
/// own choice (xdg-terminal-exec), then any installed terminal.
fn terminal_for(apps: &[AppEntry], windows: &[WindowInfo]) -> Option<Vec<String>> {
    let terminals: Vec<&AppEntry> = apps.iter().filter(|a| a.kinds.iter().any(|k| k == "terminal") && a.kinds.iter().any(|k| k == "emulator")).collect();
    let open = terminals.iter().find(|a| windows.iter().any(|w| app_owns(Some(a), "", w)));
    let command = |a: &AppEntry| Some(crate::util::split_command_line(&a.exec)).filter(|c| !c.is_empty());
    if let Some(app) = open {
        return command(app);
    }
    if crate::privileged::on_path("xdg-terminal-exec") {
        return Some(vec!["xdg-terminal-exec".to_string()]);
    }
    terminals.first().and_then(|a| command(a))
}

/// Why a command that changes packages or snapshots doesn't run as a
/// command: the root service's actions do it, shown in a terminal, or it's
/// left to the user. Reading (queries, searches, help) isn't caught.
fn package_job(command: &str) -> Option<String> {
    const SERVICE: &str = "It needs no password and is shown in a terminal as it runs.";
    let instead = |actions: &str| Some(format!("Nothing ran: use {} instead. {}", actions, SERVICE));
    let theirs = |what: &str| Some(format!("Nothing ran: {} Tell them it's theirs to do in a terminal.", what));
    let program = crate::safety::risk::first_program(command)?;
    let words: Vec<&str> = command.split_whitespace().skip_while(|w| w.rsplit('/').next() != Some(program.as_str())).skip(1).collect();
    let any = |verbs: &[&str]| words.iter().any(|w| verbs.contains(w));
    let helping = words.len() == 1 && ["--help", "-h", "--version", "-V"].contains(&words[0]);
    if helping {
        return None;
    }
    // pacman's operation: -S, -R, -U, -Q… (the first short option).
    let op = words.iter().find(|w| w.starts_with('-') && !w.starts_with("--")).map(|w| w.to_string());
    let pacman_change = |op: &Option<String>| match op.as_deref().and_then(|o| o.chars().nth(1)) {
        Some('S') => {
            let o = op.as_deref().unwrap_or_default();
            !(o.contains('s') || o.contains('i') || o.contains('c') || o.contains('g') || o.contains('l') || o.contains('p'))
        }
        Some('R') | Some('U') => true,
        _ => false,
    };
    match program.as_str() {
        "timeshift" | "snapper" => instead("list_snapshots, make_snapshot or delete_snapshot (restoring is theirs)"),
        "pacman" => match op.as_deref().and_then(|o| o.chars().nth(1)) {
            Some('U') => theirs("installing a package file isn't done by MAVIS: only packages from the repositories."),
            Some('R') => instead("remove_packages"),
            Some('S') if pacman_change(&op) => instead("update_system or install_packages"),
            _ => None,
        },
        // AUR helpers run build scripts from the internet; bare, they update.
        "yay" | "paru" if op.is_none() || pacman_change(&op) => {
            theirs("AUR packages run build scripts from the internet, so MAVIS doesn't install, update or remove them. For packages from the repositories, use install_packages, remove_packages or update_system.")
        }
        "makepkg" => theirs("building a package runs its build script, which MAVIS doesn't do."),
        "apt" | "apt-get" | "dnf" | "yum" | "zypper" => {
            if any(&["remove", "purge", "autoremove", "erase", "rm"]) {
                instead("remove_packages")
            } else if any(&["install", "reinstall", "upgrade", "full-upgrade", "dist-upgrade", "update", "up", "in", "dup", "distro-sync"]) {
                instead("update_system or install_packages")
            } else {
                None
            }
        }
        "dpkg" | "rpm" if words.iter().any(|w| ["-i", "--install", "-r", "--remove", "-P", "--purge", "-e", "--erase", "-U", "--upgrade"].contains(w)) => {
            theirs("installing or removing a package file isn't done by MAVIS.")
        }
        "flatpak" | "snap" if any(&["install", "remove", "uninstall", "update", "refresh"]) => {
            theirs("MAVIS changes packages only through the system's own package manager, not Flatpak or Snap.")
        }
        _ => None,
    }
}

const AFTER_FAILURE: &str = "Nothing ran: a step of this already failed, and you never try again as root on your own. Tell them what failed; trying it as root is theirs to ask for.";

fn with_root(command: &str) -> String {
    let command = command.trim();
    // "sudo …" is asked the same way; it skipped the answer-for-them below.
    let bare = ["sudo ", "pkexec "].iter().find_map(|p| command.strip_prefix(p)).unwrap_or(command).trim();
    let words: Vec<&str> = bare.split_whitespace().collect();
    let needs_root = match words.as_slice() {
        ["pacman", op, ..] => {
            let op = op.trim_start_matches('-');
            match op.chars().next() {
                // -S installs or updates, unless it only looks (-Ss, -Si, -Sl, -Sg, -Sp).
                Some('S') => !op.chars().any(|c| "silgp".contains(c)),
                Some('R' | 'U' | 'D') => true,
                _ => false,
            }
        }
        ["apt" | "apt-get" | "dnf" | "yum" | "zypper", verb, ..] => matches!(
            *verb,
            "install" | "remove" | "purge" | "upgrade" | "update" | "full-upgrade" | "dist-upgrade" | "autoremove" | "erase" | "dup"
        ),
        ["systemctl", verb, ..] => matches!(*verb, "start" | "stop" | "restart" | "enable" | "disable" | "mask" | "unmask"),
        _ => false,
    };
    if !needs_root {
        return command.to_string();
    }
    // The owner said yes once already; nobody can type "y" to a prompt
    // here, so the package manager is told the answer.
    let answer = match words[0] {
        "pacman" => "--noconfirm",
        "apt" | "apt-get" | "dnf" | "yum" => "-y",
        _ => "",
    };
    if answer.is_empty() || words.contains(&answer) || words.contains(&"--yes") || words.contains(&"--assume-yes") {
        format!("pkexec {}", bare)
    } else {
        format!("pkexec {} {}", bare, answer)
    }
}

/// Each part of a request with the call the model wrote for it, so the
/// conversation shows one call for each part that ran.
fn split_calls(action: &str, call: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = action.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let calls: Vec<&str> = call.split_inclusive("</tool_call>").map(str::trim).filter(|c| !c.is_empty()).collect();
    lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let written = if calls.len() == lines.len() { calls[i] } else if lines.len() == 1 { call } else { line };
            (line.to_string(), written.to_string())
        })
        .collect()
}

/// Nothing needed doing because it's already so: not a failure.
fn already_so(fact: &str) -> bool {
    fact.starts_with("Nothing was done:") && fact.contains(" already ")
}

/// What a look-up online found, or why it found nothing, as the model is told.
fn looked_up_fact(payload: &serde_json::Value) -> String {
    let query = payload["query"].as_str().unwrap_or_default();
    let place = payload["location"].as_str().unwrap_or_default();
    match payload["text"].as_str().filter(|t| !t.trim().is_empty()) {
        Some(text) => format!(
            "You looked up \"{}\" online. {} What the search found:\n{}\nAnswer their question from what it found, in a sentence or two. If it doesn't say, or it's about another place, say so; don't guess.",
            query, place, text
        ),
        None => format!(
            "You tried to look up \"{}\" online, but {}. Say you couldn't look it up just now; don't guess.",
            query,
            payload["error"].as_str().unwrap_or("it didn't work")
        ),
    }
}

/// The end of `text`, at most `max` bytes, cut at a character boundary.
fn latest(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("(earlier steps left out) …{}", &text[start..])
}

/// What was told for a request, in order, with things done one after
/// another said once: "done this: a; then b." rather than each on its own.
fn all_told(told: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    for fact in told {
        match (fact.strip_prefix(DONE), out.last_mut()) {
            (Some(part), Some(last)) if last.starts_with(DONE) => {
                *last = format!("{}; then {}", last.trim_end_matches('.'), part);
            }
            _ => out.push(fact.clone()),
        }
    }
    out.join(" ")
}

/// The last `days` days, from local midnight, and how to name them.
fn days_window(days: u64) -> (chrono::DateTime<chrono::Local>, chrono::DateTime<chrono::Local>, String) {
    let now = chrono::Local::now();
    let midnight = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(chrono::Local).single())
        .unwrap_or(now);
    let start = midnight - chrono::Duration::days(days.saturating_sub(1) as i64);
    let label = match days {
        1 => "today".to_string(),
        2 => "since yesterday".to_string(),
        n => format!("over the last {} days", n),
    };
    (start, now, label)
}

/// A fact to remember must restate what the user said: most of its words
/// were theirs.
fn restates(fact: &str, said: &str) -> bool {
    let words = |t: &str| -> Vec<String> {
        normalize(&t.to_lowercase()).split_whitespace().filter(|w| w.len() > 2).map(String::from).collect()
    };
    let (fact, said) = (words(fact), words(said));
    !fact.is_empty() && fact.iter().filter(|w| said.contains(w)).count() * 2 >= fact.len()
}

/// What a request comes to: actions to run, or a fact for MAVIS to tell in
/// its own words (what couldn't be done, or what was looked up).
type Step = Result<serde_json::Value, String>;

/// The plan for a close request.
fn close_plan(close: Close) -> Step {
    match close {
        Close::Windows { app, ids } => {
            info!("Planner: close request — {} ({} window(s))", app, ids.len());
            Ok(serde_json::json!([{"type": "close", "app": app, "windows": ids}]))
        }
        Close::NotOpen(app) => Err(format!("Nothing was closed: {} isn't open.", app)),
        Close::Unsupported => Err("Nothing was closed: you can't close windows on this desktop yet.".into()),
        Close::NoFocus => Err("Nothing was closed: you can't tell which window is focused. Ask which app to close.".into()),
        Close::Mine(app) => Err(format!("Nothing was closed: that {} window is the one you run in.", app)),
        Close::Which(names) => Err(which_one(&names)),
    }
}

/// One thing MAVIS can do. This says what it does, not how anyone asks for
/// it: understanding the request is the model's job.
struct Action {
    name: &'static str,
    args: &'static str,
    what: &'static str,
    /// A system op runs as is; None means a planner builds it.
    op: Option<&'static str>,
    /// The argument names an app or site, so it must come from the user.
    names_target: bool,
}

const fn act(name: &'static str, args: &'static str, what: &'static str, op: Option<&'static str>, names_target: bool) -> Action {
    Action { name, args, what, op, names_target }
}

const ACTIONS: &[Action] = &[
    act("open", "<app>", "open an installed app", None, true),
    act("open_website", "<website>", "open a website in the browser", None, true),
    act("close", "<app>", "close an app's windows", None, true),
    act("close_focused", "", "close the window in front", None, false),
    act("close_last_opened", "", "close the app you opened last", None, false),
    act("workspace", "<number>", "switch to a workspace", None, false),
    act("fullscreen", "<app>", "make an app's window full screen", None, true),
    act("fullscreen_focused", "", "make the window in front full screen", None, false),
    act("move_to_workspace", "<number> <app>", "move an app's window (or, without an app, the one in front) to a workspace", None, false),
    act("volume_set", "<0-100>", "set the speaker volume in percent", Some("volume_set"), false),
    act("volume_up", "", "turn the volume up a step", Some("volume_up"), false),
    act("volume_down", "", "turn the volume down a step", Some("volume_down"), false),
    act("mute", "", "mute or unmute the speakers", Some("volume_mute"), false),
    act("brightness_set", "<0-100>", "set the screen brightness in percent", Some("brightness_set"), false),
    act("brightness_up", "", "make the screen brighter a step", Some("brightness_up"), false),
    act("brightness_down", "", "make the screen dimmer a step", Some("brightness_down"), false),
    act("bluetooth_on", "", "turn Bluetooth on", Some("bluetooth_on"), false),
    act("bluetooth_off", "", "turn Bluetooth off", Some("bluetooth_off"), false),
    act("bluetooth_connect", "<device>", "connect a paired Bluetooth device by its name, turning Bluetooth on first", None, false),
    act("bluetooth_disconnect", "<device>", "disconnect a connected Bluetooth device", None, false),
    act("bluetooth_forget", "<device>", "remove a paired Bluetooth device, so it's no longer paired", None, false),
    act("wifi_on", "", "turn Wi-Fi on", Some("wifi_on"), false),
    act("wifi_off", "", "turn Wi-Fi off", Some("wifi_off"), false),
    act("lock", "", "lock the screen", Some("lock"), false),
    act("logout", "", "log the user out", Some("logout"), false),
    act("suspend", "", "put the computer to sleep", Some("suspend"), false),
    act("poweroff", "", "shut the computer down", Some("poweroff"), false),
    act("reboot", "", "restart the computer", Some("reboot"), false),
    act("play", "<what> [on <site or app>]", "play music or a video", None, false),
    act("search", "<what> [on <site or app>]", "open a search in a site or app for the user to look at, without playing anything; you don't see the results", None, false),
    act("web_search", "<what>", "open a web search in the browser for the user to read; you don't see the results", None, false),
    act("look_up_online", "<search words>", "search the internet and read what it says, to answer: news, release dates, prices, weather, opening times, sports, anything outside this computer", None, false),
    act("update_system", "", "update the whole system through its package manager; no password is needed. What it would change is read first, and anything risky is asked about", None, false),
    act("pending_updates", "", "find out which updates are waiting to install, and how many; it installs nothing", None, false),
    act("read_news", "", "read the distribution's official news online (Arch news) and tell them what's new; only when they ask for the news", None, false),
    act("install_packages", "<names>", "install packages from the system's repositories, names separated by spaces; no password is needed", None, false),
    act("remove_packages", "<names>", "remove installed packages, names separated by spaces; they're asked about first, with everything else that would go", None, false),
    act("list_snapshots", "", "list the system's snapshots (Timeshift or Snapper), oldest first", None, false),
    act("make_snapshot", "<comment>", "make a new system snapshot with that comment", None, false),
    act("delete_snapshot", "<name>", "delete one snapshot by its exact name (in brackets) from list_snapshots; never the newest or the only one, and never several at once. To replace a snapshot, make the new one first, then delete the old one", None, false),
    act("back_up_memory", "", "make a backup of your own memory now (encrypted, into the backup folder); the newest seven are kept", None, false),
    act("check_system", "", "check how the machine fits together (running kernel against installed, modules and headers, DKMS, the NVIDIA module against its driver, CUDA, failed services) and what changed between boots, to answer why something like the graphics card or Wi-Fi isn't working", None, false),
    act("pause", "", "pause what's playing", Some("media_pause"), false),
    act("resume", "", "resume what was playing", Some("media_play"), false),
    act("next", "", "skip to the next track", Some("media_next"), false),
    act("previous", "", "go back a track", Some("media_previous"), false),
    act("seek", "<seconds>", "skip forward in what's playing by that many seconds, or back with a minus (-10)", Some("media_seek"), false),
    act("undo", "", "undo your last action", None, false),
    act("stop", "", "stop talking, or pause what's playing if you're quiet", None, false),
    act("confirm", "", "yes to the question you just asked", None, false),
    act("cancel", "", "no to the question you just asked", None, false),
    act("system_changes", "<number>", "look up what already changed on the system (updates, installs, removals) over that many days counting today (1 is today only; yesterday needs 2), to answer a question about it; updates still waiting to install are pending_updates", None, false),
    act("update_details", "", "look up the details of the system update you last mentioned, or the latest one, with the names of the packages, to answer a question about it", None, false),
    act("user_history", "<number>", "look up what the user did over that many days, to answer a question about their past", None, false),
    act("remember", "<fact>", "keep a lasting fact the user told you about themselves", None, false),
    act("user_name", "<name>", "the user tells you their name or what to call them", None, false),
    act("plan", "<what you'll do>", "before changing anything in a job of several steps, say what you'll do, step by step, naming exactly what you'll change, for them to agree to", None, false),
    act("find_space", "<folder>", "find what could go to free up space in a folder of theirs (~ for all of it): caches, build output, old downloads, biggest first, to tell them and let them choose; it moves nothing", None, false),
    act("trash", "<path>", "move a file or folder in their home folder to the Trash, where it can be restored: the only way to delete anything", None, false),
    act("run_command", "<command>", "run a shell command on this computer: to find out anything the facts don't say (then answer from what it prints), or to do something no other function does", None, false),
];

/// What was done, in words rather than as the call: "Done: volume_set 30"
/// tends to be read out as it is.
const DONE: &str = "You have just done this for them: ";

fn done(line: &str) -> String {
    let (name, arg) = line.split_once(' ').map_or((line, ""), |(n, a)| (n, a.trim()));
    match ACTIONS.iter().find(|a| a.name == name) {
        Some(action) if arg.is_empty() => format!("{}{}.", DONE, action.what),
        Some(action) => format!("{}{} ({}).", DONE, action.what, arg),
        None => format!("{}{}.", DONE, line),
    }
}

/// The actions as the model is shown them. Confirm and cancel only while
/// a question is open.
fn action_menu(question_open: bool) -> Vec<String> {
    ACTIONS
        .iter()
        .filter(|a| question_open || !matches!(a.name, "confirm" | "cancel"))
        .map(|a| match a.args {
            "" => format!("{}: {}", a.name, a.what),
            args => format!("{} {}: {}", a.name, args, a.what),
        })
        .collect()
}

/// Whether an app or site the model named was mentioned by the user, by
/// name or by kind ("the browser"). "Open About Desk" for "what is open on
/// workspace one" is rejected: the model made it up.
/// Updates waiting to install: from the root service, which syncs the
/// package lists first where it has to, or read as the user.
async fn waiting_updates() -> String {
    use crate::privileged::packages::Manager;
    if crate::privileged::available() {
        if let Ok(reply) = crate::privileged::ask(&crate::privileged::Request::PreviewUpdate).await {
            if reply.ok {
                return waiting_told(&reply.pending, reply.stale);
            }
        }
    }
    let Some(manager) = Manager::detect() else {
        return "No package manager you know was found on this system.".into();
    };
    // Only root syncs apt's lists, so as the user they're as of the last sync.
    let steps: Vec<Vec<String>> = manager.preview_update().into_iter().filter(|step| step.get(1).map(String::as_str) != Some("update")).collect();
    let mut text = String::new();
    for step in steps {
        let run = tokio::process::Command::new(&step[0]).args(&step[1..]).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
        let out = match tokio::time::timeout(std::time::Duration::from_secs(120), run).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => return format!("Waiting updates couldn't be read: {} didn't run ({}).", step[0], e),
            Err(_) => return format!("Waiting updates couldn't be read: {} took too long.", step[0]),
        };
        // checkupdates ends with 2 when nothing waits, pacman -Qu with 1, dnf with 100 when something does.
        let code = out.status.code();
        let nothing = match manager {
            Manager::Pacman if manager.preview_is_fresh() => code == Some(2),
            Manager::Pacman => code == Some(1),
            Manager::Dnf => code == Some(100),
            _ => false,
        };
        if !out.status.success() && !nothing {
            let said = String::from_utf8_lossy(&out.stderr);
            return format!("Waiting updates couldn't be read: {}", crate::util::truncate_bytes(said.trim(), 200));
        }
        text = String::from_utf8_lossy(&out.stdout).into_owned();
    }
    waiting_told(&manager.read_update(&text), !manager.preview_is_fresh() || manager == Manager::Apt)
}

/// Room to tell an outcome in: a list asked for is said whole.
fn tell_tokens(fact: &str) -> u64 {
    (fact.len() as u64 / 3).clamp(96, 320)
}

/// How many updates wait and which, with their versions.
fn waiting_told(pending: &[crate::privileged::packages::updates::Pending], stale: bool) -> String {
    const SHOWN: usize = 30;
    let when = if stale { " as of the last sync of the package lists" } else { "" };
    let named: Vec<String> = pending
        .iter()
        .take(SHOWN)
        .map(|p| match (&p.old, &p.new, p.removed) {
            (_, _, true) => format!("{} (removed)", p.name),
            (Some(old), Some(new), _) => format!("{} {} to {}", p.name, old, new),
            (None, Some(new), _) => format!("{} {}", p.name, new),
            _ => p.name.clone(),
        })
        .collect();
    let more = pending.len().saturating_sub(SHOWN);
    let more = if more > 0 { format!(", plus {} not named here", more) } else { String::new() };
    match pending.len() {
        0 => format!("No updates are waiting{}.", when),
        1 => format!("1 update is waiting{}: {}.", when, named.join(", ")),
        n => format!("{} updates are waiting{}: {}{}.", n, when, named.join(", "), more),
    }
}

/// For how many things said in a new conversation the last one is noted.
const LAST_TIME_TURNS: usize = 3;

/// When something was, as said: "earlier today", "yesterday evening", "last night",
/// "on Monday", "on 3 December".
fn when_it_was(at: chrono::DateTime<chrono::Utc>, now: chrono::DateTime<chrono::Utc>) -> String {
    use chrono::Timelike;
    let (at, now) = (at.with_timezone(&chrono::Local), now.with_timezone(&chrono::Local));
    let part = match at.hour() {
        5..=11 => "morning",
        12..=16 => "afternoon",
        17..=20 => "evening",
        _ => "night",
    };
    if now - at < chrono::Duration::hours(1) {
        return "a little while ago".into();
    }
    match (now.date_naive() - at.date_naive()).num_days() {
        ..=0 => "earlier today".into(),
        1 if part == "night" => "last night".into(),
        1 => format!("yesterday {}", part),
        2..=6 => format!("on {}", at.format("%A")),
        _ => format!("on {}", at.format("%-d %B")),
    }
}

/// Words that ask for something to be opened.
const OPENING: &[&str] = &["open", "reopen", "start", "launch", "run", "load", "visit", "go", "bring", "fire", "pull", "show", "take", "try"];
/// Words that point at something said before: "open another one".
const POINTING: &[&str] = &["one", "it", "that", "this", "again", "another", "same", "too", "back"];

/// Whether what was just said can ask to open `target`: it names the app
/// ("Firefox, please"), or asks to open and points back at one named
/// before ("open another one").
fn asks_to_open(said: &str, target: &str, apps: &[AppEntry]) -> bool {
    let words = normalize(said);
    let words: Vec<&str> = words.split_whitespace().collect();
    grounded(target, said, apps) || (words.iter().any(|w| OPENING.contains(w)) && words.iter().any(|w| POINTING.contains(w)))
}

/// A command that would end MAVIS itself: one that kills processes, or
/// stops a service, naming its own (mavis_core, mavis.worker, mavis-key).
fn ends_mavis(command: &str) -> bool {
    let lower = command.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '`' | '$')).collect();
    let kills = words.iter().any(|w| matches!(*w, "kill" | "pkill" | "killall" | "xkill"));
    let stops = words.contains(&"systemctl") && words.iter().any(|w| matches!(*w, "stop" | "restart" | "kill"));
    (kills || stops) && lower.contains("mavis")
}

/// A command naming MAVIS's own sockets: the root service there installs
/// and removes packages, which only its actions may ask for. (Sandboxed,
/// those folders are empty anyway; this covers commands run without it.)
fn reaches_own_socket(command: &str) -> bool {
    let lower = command.to_lowercase();
    ["/run/mavis", "root.sock", "worker.sock", "hotkey.sock"].iter().any(|s| lower.contains(s))
}

/// A word spelled out letter by letter: "M-A-N-A-V" or "M A N A V".
fn spelled(said: &str) -> Option<String> {
    let letter = |w: &str| w.len() == 1 && w.chars().all(|c| c.is_ascii_alphabetic());
    for word in said.split_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        let parts: Vec<&str> = word.split(['-', '.']).collect();
        if parts.len() >= 3 && parts.iter().all(|p| letter(p)) {
            return Some(parts.concat());
        }
    }
    let words: Vec<&str> = said.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).collect();
    words
        .split(|w| !letter(w))
        .find(|run| run.len() >= 3)
        .map(|run| run.concat())
}

fn grounded(target: &str, said: &str, apps: &[AppEntry]) -> bool {
    // An app's action: the app was named, and something of the action
    // ("a private window in Surfy").
    if let Some((app, action)) = target.split_once(':') {
        let said_words = normalize(&said.to_lowercase());
        let said_words: Vec<&str> = said_words.split_whitespace().collect();
        return grounded(app, said, apps)
            && normalize(&action.to_lowercase()).split_whitespace().any(|w| w.len() >= 3 && said_words.contains(&w));
    }
    let clean = |s: &str| normalize(&s.to_lowercase());
    let said = clean(said);
    let said_words: std::collections::HashSet<&str> = said.split_whitespace().collect();
    let compact: String = said.split_whitespace().collect();
    let mut allowed = std::collections::HashSet::new();
    for app in apps {
        let name = clean(&app.name);
        let named = !name.is_empty() && compact.contains(&name.split_whitespace().collect::<String>());
        if named || app.kinds.iter().any(|k| said_words.contains(k.as_str())) {
            allowed.extend(name.split_whitespace().map(str::to_string));
        }
    }
    clean(target)
        .split_whitespace()
        .all(|w| said_words.contains(w) || allowed.contains(w) || (w.len() >= 3 && compact.contains(w)))
}

/// Whether a path is one the user asked about: a word of its name is one
/// they said ("the old logs" covers 2026-01.log), or they asked for
/// everything in its folder ("everything in Downloads" covers ~/Downloads/x.zip).
fn asked_for(path: &str, said: &str) -> bool {
    let said = normalize(&said.to_lowercase());
    let said_words: Vec<&str> = said.split_whitespace().collect();
    let compact: String = said_words.concat();
    let words = |part: &str| -> Vec<String> {
        part.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(str::to_string).collect()
    };
    let matches = |w: &str| {
        said_words.iter().any(|s| {
            *s == w || s.strip_suffix('s') == Some(w) || s.strip_suffix("es") == Some(w) || w.strip_suffix('s') == Some(*s)
        }) || (w.len() >= 4 && compact.contains(w))
    };
    let path = std::path::Path::new(path.trim_end_matches('/'));
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let folder = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // The folder counts only for "everything in …": "the alpha project"
    // doesn't cover the rest of ~/Projects.
    let whole = said_words.iter().any(|w| ["everything", "all", "every", "anything", "contents"].contains(w));
    words(&name).iter().any(|w| matches(w)) || (whole && words(&folder).iter().any(|w| matches(w)))
}

/// Open an app (by name, or by kind when only one fits) or a website.
/// "Open Brave" sometimes comes back as the website brave.com: when the
/// user didn't say the website and an installed app has its name, the app.
fn app_for_website<'a>(target: &str, said: &str, apps: &'a [AppEntry]) -> Option<&'a str> {
    if !looks_like_domain(target) || said.to_lowercase().contains(&target.to_lowercase()) {
        return None;
    }
    let host = target.split('/').next()?.trim_start_matches("www.");
    find_named_app(host.split('.').next()?, apps).map(|a| a.name.as_str())
}

fn open_plan(target: &str, apps: &[AppEntry]) -> Step {
    let open = |target: String, args: Vec<String>| Ok(serde_json::json!([{"type": "app", "target": target, "args": args}]));
    if target.contains("://") {
        return open(target.to_string(), vec![]);
    }
    // One of an app's own actions, named "App: Action".
    if let Some(exec) = app_action(target, apps) {
        let mut parts = crate::util::split_command_line(&exec).into_iter();
        return open(parts.next().unwrap_or_default(), parts.collect());
    }
    if looks_like_domain(target) {
        return open(format!("https://{}", target), vec![]);
    }
    let of_kind = apps_of_kind(target, apps);
    let app = find_named_app(target, apps).or(match of_kind.as_slice() {
        [one] => Some(*one),
        _ => None,
    });
    if let Some(app) = app {
        let mut parts = crate::util::split_command_line(&app.exec).into_iter();
        let bin = parts.next().unwrap_or_default();
        return open(bin, parts.collect());
    }
    if of_kind.len() > 1 {
        let names: Vec<String> = of_kind.iter().map(|a| a.name.clone()).collect();
        return Err(which_one(&names));
    }
    // Installed since MAVIS started (in a task, say): its program by name.
    if let Some(program) = program_on_path(target) {
        return open(program, vec![]);
    }
    Err(format!("Nothing was opened: no installed app is called {}.", target))
}

/// The command for "App: Action", one of the actions an app's desktop
/// entry gives ("Surfy: New Private Window").
fn app_action(target: &str, apps: &[AppEntry]) -> Option<String> {
    let (app, action) = target.split_once(':')?;
    let app = find_named_app(app.trim(), apps)?;
    let wanted = normalize(action.trim());
    app.actions.iter().find(|(name, _)| normalize(name) == wanted).map(|(_, exec)| exec.clone())
}

/// Whether a failure says the program was used wrongly: an option or
/// argument it doesn't know, or its usage printed back.
fn misused(printed: &str) -> bool {
    const SIGNS: &[&str] = &[
        "unrecognized option", "unrecognised option", "unknown option", "invalid option", "illegal option",
        "unknown argument", "unexpected argument", "invalid argument", "no such option", "unknown command",
        "invalid command", "usage:", "--help' for more", "--help for more",
    ];
    let printed = printed.to_lowercase();
    SIGNS.iter().any(|s| printed.contains(s))
}

/// A program of that name on PATH ("Steam" -> "steam"), for an app the
/// list from startup doesn't know yet. One plain word only.
fn program_on_path(name: &str) -> Option<String> {
    let name = name.trim().to_lowercase();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).any(|dir| dir.join(&name).is_file()).then_some(name)
}

/// Close an app's windows, never MAVIS's own; "this window" is the focused one.
fn close_target(
    target: &str,
    windows: &[WindowInfo],
    apps: &[AppEntry],
    spared: &std::collections::HashSet<u32>,
) -> Step {
    close_plan(close_app(Some(target), windows, apps, spared))
}

/// What closing an app (or, with None, the focused window) means right now.
/// MAVIS's own windows are left out.
fn close_app(
    target: Option<&str>,
    windows: &[WindowInfo],
    apps: &[AppEntry],
    spared: &std::collections::HashSet<u32>,
) -> Close {
    let found = match target {
        None => match windows.iter().find(|w| w.is_focused) {
            None => return Close::NoFocus,
            Some(w) => match w.id {
                None => return Close::Unsupported,
                Some(id) => {
                    let words = window_app_words(&w.app_name);
                    let name = find_app(&words, apps).map(|a| a.name.clone()).unwrap_or(words);
                    Close::Windows { app: name, ids: vec![id] }
                }
            },
        },
        Some(target) => {
            let target = normalize(&target.to_lowercase());
            let app = find_named_app(&target, apps);
            let matching: Vec<&WindowInfo> = windows
                .iter()
                .filter(|w| {
                    let words = window_app_words(&w.app_name);
                    words == target || app_owns(app, &target, w)
                })
                .collect();
            if matching.is_empty() {
                match app {
                    Some(a) => Close::NotOpen(a.name.clone()),
                    None => close_by_kind(&target, windows, apps).unwrap_or(Close::NotOpen(target.clone())),
                }
            } else if matching.iter().any(|w| w.id.is_none()) {
                Close::Unsupported
            } else {
                let name = app.map(|a| a.name.clone()).unwrap_or(target.clone());
                Close::Windows { app: name, ids: matching.iter().filter_map(|w| w.id).collect() }
            }
        }
    };
    let Close::Windows { app, ids } = found else { return found };
    let mine = |id: &u64| windows.iter().any(|w| w.id == Some(*id) && w.pid.is_some_and(|p| spared.contains(&p)));
    let kept: Vec<u64> = ids.iter().copied().filter(|id| !mine(id)).collect();
    if kept.is_empty() {
        Close::Mine(app)
    } else {
        Close::Windows { app, ids: kept }
    }
}

/// Names a failed command couldn't find: the paths in its "No such file"
/// errors, and what was quoted in the command.
fn missing_names(printed: &str, command: &str) -> Vec<String> {
    let quoted = |text: &str| -> Vec<String> {
        text.split(['\'', '"', '‘', '’'])
            .skip(1)
            .step_by(2)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.starts_with('-'))
            .collect()
    };
    let mut names: Vec<String> = printed.lines().filter(|l| l.contains("No such file")).flat_map(quoted).collect();
    names.extend(quoted(command));
    names.dedup();
    names
}

/// Files and folders in the home folder, a few levels down, whose names are
/// like one of these, best first: most of its words in the name, each word
/// as it is or misheard ("text" for "test"), or close to it as a whole
/// ("downwards" for "Downloads"). Hidden ones are skipped.
fn like_named(missing: &[String], home: &std::path::Path) -> Vec<String> {
    use crate::system::state::{likeness, squash};
    const DEPTH: usize = 3;
    const LOOKED_AT: usize = 20_000;
    const FOUND: usize = 5;
    let stem = |name: &str| squash(name.rsplit_once('.').map_or(name, |(s, _)| if s.is_empty() { name } else { s }));
    let words_of = |name: &str| -> Vec<String> {
        name.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).filter(|w| w.len() >= 3).collect()
    };
    let wanted: Vec<(Vec<String>, String)> = missing
        .iter()
        .map(|m| m.rsplit('/').next().unwrap_or(m))
        .filter(|m| !m.is_empty())
        .map(|m| (words_of(m), stem(m)))
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    // How alike a name is to what's missing, 0 to 1.
    let score = |name: &str| -> f32 {
        let lower = name.to_lowercase();
        let tokens = words_of(name);
        wanted
            .iter()
            .map(|(words, whole)| {
                let by_words = if words.is_empty() {
                    0.0
                } else {
                    let hit = |w: &String| lower.contains(w.as_str()) || tokens.iter().any(|t| likeness(w, t) >= 0.7);
                    words.iter().filter(|w| hit(w)).count() as f32 / words.len() as f32
                };
                by_words.max(likeness(whole, &stem(name)))
            })
            .fold(0.0, f32::max)
    };
    let mut found: Vec<(f32, usize, String)> = Vec::new();
    let mut looked = 0;
    let mut queue = std::collections::VecDeque::from([(home.to_path_buf(), 0usize)]);
    'walk: while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            looked += 1;
            if looked > LOOKED_AT {
                break 'walk;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let alike = score(&name);
            if alike >= 0.6 {
                found.push((alike, depth, path.display().to_string()));
            }
            if depth + 1 < DEPTH && entry.file_type().is_ok_and(|t| t.is_dir()) {
                queue.push_back((path, depth + 1));
            }
        }
    }
    found.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    found.into_iter().take(FOUND).map(|(_, _, path)| path).collect()
}

/// The window an app name means (the focused one of its windows), or the
/// focused window when no app is named.
fn window_for<'a>(target: Option<&str>, windows: &'a [WindowInfo], apps: &[AppEntry]) -> Option<&'a WindowInfo> {
    match target {
        None => windows.iter().find(|w| w.is_focused),
        Some(t) => {
            let app = find_named_app(t, apps).or_else(|| apps_of_kind(t, apps).into_iter().next());
            windows.iter().filter(|w| app_owns(app, t, w)).max_by_key(|w| w.is_focused)
        }
    }
}

/// Full screen for an app's window, or with None the focused one.
fn fullscreen_plan(target: Option<&str>, windows: &[WindowInfo], apps: &[AppEntry]) -> Step {
    match window_for(target, windows, apps).and_then(|w| w.id) {
        Some(id) => Ok(serde_json::json!([{"type": "fullscreen", "window": id}])),
        None => Err(match target {
            None => "Nothing changed: you can't tell which window they mean.".to_string(),
            Some(t) => format!("Nothing changed: {} isn't open.", t),
        }),
    }
}

/// The installed app a plan launches, by its program.
fn launched_app(plan: &serde_json::Value, apps: &[AppEntry]) -> Option<String> {
    let actions = plan.as_array().cloned().unwrap_or_else(|| vec![plan.clone()]);
    let target = actions
        .iter()
        .find(|a| a.get("type").and_then(|t| t.as_str()) == Some("app"))?
        .get("target")?
        .as_str()?
        .to_string();
    let program = |exec: &str| crate::util::split_command_line(exec).into_iter().next().unwrap_or_default();
    apps.iter().find(|a| program(&a.exec) == target || program(&a.exec).rsplit('/').next() == target.rsplit('/').next()).map(|a| a.name.clone())
}

/// What "close <app>" turned out to mean.
#[derive(Debug, PartialEq)]
enum Close {
    /// Open windows of the app, by the compositor's ids.
    Windows { app: String, ids: Vec<u64> },
    /// Installed, but nothing of it is open.
    NotOpen(String),
    /// It's open, but this desktop gives no way to close it.
    Unsupported,
    /// "Close it", with no focused window known.
    NoFocus,
    /// Every window it named is MAVIS's own terminal.
    Mine(String),
    /// Several apps of the kind named are open.
    Which(Vec<String>),
}

/// "Close the terminal": the open windows of apps of that kind. One app
/// is closed (after asking); several are asked about by name.
fn close_by_kind(target: &str, windows: &[WindowInfo], apps: &[AppEntry]) -> Option<Close> {
    let of_kind = apps_of_kind(target, apps);
    if of_kind.is_empty() {
        return None;
    }
    let windows_of = |a: &AppEntry| -> Vec<u64> { windows.iter().filter(|w| app_owns(Some(a), "", w)).filter_map(|w| w.id).collect() };
    let open: Vec<(&AppEntry, Vec<u64>)> =
        of_kind.into_iter().map(|a| (a, windows_of(a))).filter(|(_, ids)| !ids.is_empty()).collect();
    match open.as_slice() {
        [] => Some(Close::NotOpen(format!("The {}", target))),
        [(app, ids)] => Some(Close::Windows { app: app.name.clone(), ids: ids.clone() }),
        many => Some(Close::Which(many.iter().map(|(a, _)| a.name.clone()).collect())),
    }
}

/// The processes MAVIS runs inside: itself, its parent, theirs, up to
/// init. A window belonging to one of these is the terminal it was
/// started from.
pub fn own_process_tree() -> std::collections::HashSet<u32> {
    let mut pids = std::collections::HashSet::new();
    let mut pid = std::process::id();
    while pid > 1 && pids.insert(pid) {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid)).unwrap_or_default();
        // "pid (comm) state ppid …"; comm may hold spaces, so read after ')'.
        pid = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(1))
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
    }
    pids
}

/// The open windows with the user's window marked focused. While the orb
/// has focus none is, and "close it" found nothing to close.
fn with_focus(windows: &[WindowInfo], active: Option<&WindowInfo>) -> Vec<WindowInfo> {
    let mut windows = windows.to_vec();
    if !windows.iter().any(|w| w.is_focused) {
        if let Some(id) = active.and_then(|a| a.id) {
            for w in windows.iter_mut().filter(|w| w.id == Some(id)) {
                w.is_focused = true;
            }
        }
    }
    windows
}

/// "org.example.Filey" → "filey", "surfy-browser" → "surfy browser".
fn window_app_words(app_id: &str) -> String {
    let last = app_id.rsplit('.').next().unwrap_or(app_id);
    let spaced: String = last
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub struct Planner {
    bus: Arc<EventBus>,
    working: Arc<RwLock<WorkingMemory>>,
    /// Scanned once at startup rather than per utterance — 100+ file reads
    /// on every spoken word would be wasteful. New installs are picked up
    /// on restart.
    apps: Vec<AppEntry>,
    recall: Arc<Mutex<RecallStore>>,
    long_term: Arc<Mutex<LongTermMemory>>,
    entities: Arc<Mutex<EntityStore>>,
    /// Only set when MAVIS_SENTINEL=1. Locked inside spawn_blocking only.
    sentinel: Option<Arc<std::sync::Mutex<SentinelStore>>>,
    /// Whether the permission gate has a question open.
    awaiting: SharedAwaiting,
    /// The update MAVIS last spoke about, for "what did that update do?".
    last_told: std::sync::Mutex<Option<chrono::DateTime<chrono::Utc>>>,
    /// True while MAVIS is speaking, so "stop" knows what it means.
    speaking: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Sites for "play" and "search", and the app last played in.
    media: Media,
    /// MAVIS's own process tree, whose windows are never closed.
    spared: std::collections::HashSet<u32>,
    /// The app MAVIS last opened, for "close what you just opened".
    last_opened: std::sync::Mutex<Option<String>>,
    /// When MAVIS's speech was last cut off by the user talking over it.
    interrupted_at: std::sync::Mutex<Option<std::time::Instant>>,
    /// The request being worked out, and those the user went on to finish
    /// ("could you…" then "open the file manager"): their answers are
    /// dropped, as the next request has both parts.
    unanswered: std::sync::Mutex<Option<uuid::Uuid>>,
    /// The request being handled, steps and all: what a report answers.
    current: std::sync::Mutex<Option<uuid::Uuid>>,
    superseded: std::sync::Mutex<std::collections::HashSet<uuid::Uuid>>,
    /// The request before the current one, and requests they said "stop"
    /// to: anything still coming for those (a task's next step, a reply,
    /// a look-up) is dropped.
    before: std::sync::Mutex<Option<uuid::Uuid>>,
    /// The user's last few requests: "try again" names nothing, but what it
    /// means was named a moment ago.
    heard: std::sync::Mutex<std::collections::VecDeque<String>>,
    stopped: std::sync::Mutex<std::collections::VecDeque<uuid::Uuid>>,
    /// Requests heard lately: "stop" drops whatever is still coming for any
    /// of them, not only the one before it.
    open_requests: std::sync::Mutex<std::collections::VecDeque<uuid::Uuid>>,
    /// When the user last said something to MAVIS.
    heard_at: std::sync::Mutex<Option<std::time::Instant>>,
    /// This request's actions so far, and what was told of them: one
    /// request can take several ("open Firefox and make it full screen").
    tried: std::sync::Mutex<Vec<String>>,
    told: std::sync::Mutex<Vec<String>>,
    /// The parts of the request still to do, in order: the model picks a
    /// call for each part at once, and each runs once the one before worked.
    steps_left: std::sync::Mutex<std::collections::VecDeque<(String, String)>>,
    /// A task: a request that needs commands. After each step, the work
    /// model sees what happened and picks the next step, or answers.
    task: std::sync::atomic::AtomicBool,
    /// A command of this request failed: nothing more of it runs as root
    /// unless they ask again themselves.
    failed: std::sync::atomic::AtomicBool,
    /// How many of this task's steps failed: after two, the work model
    /// takes over a small job.
    failures: std::sync::atomic::AtomicUsize,
    /// This task runs a command that isn't a small job: its steps are the
    /// work model's.
    heavy: std::sync::atomic::AtomicBool,
    /// Programs whose own help this task has read, and the failure waiting
    /// for the help being read now.
    helped: std::sync::Mutex<std::collections::HashSet<String>>,
    helping: std::sync::Mutex<Option<String>>,
    /// The request as last sent to the model, to ask the work model the
    /// same when the quick one picked commands too big for it.
    asked: std::sync::Mutex<Option<serde_json::Value>>,
    /// They agreed to the plan for this request, said back to them first.
    agreed: std::sync::atomic::AtomicBool,
    /// The app the step just done launched, and the step waiting for its
    /// window ("…and make it full screen" needs the window to exist).
    launched: std::sync::Mutex<Option<String>>,
    after_window: std::sync::Mutex<Option<WaitingStep>>,
    /// What the user said last, for telling how its actions went.
    last_said: std::sync::Mutex<String>,
    /// Lines of conversation sent to be summarised, while that's under way.
    summarising: std::sync::Mutex<Option<usize>>,
    /// Commands run for the current request, so one question can't loop.
    steps: std::sync::atomic::AtomicUsize,
    /// A quick word while a slow answer is worked out.
    acknowledge: Acknowledge,
}

/// "On it." when an answer is taking a while, so a slow job doesn't feel
/// dead: `[persona]` in config.toml, lines split by "|", and after how
/// long. An empty list, or 0, turns it off.
#[derive(Debug, Clone, Default)]
struct Acknowledge {
    lines: Vec<String>,
    after: std::time::Duration,
    /// The request being waited on, cleared when its answer comes.
    waiting: Arc<std::sync::Mutex<Option<uuid::Uuid>>>,
    /// The line said last, so it isn't said twice running.
    last: Arc<std::sync::atomic::AtomicUsize>,
}

impl Acknowledge {
    fn from_config(text: &str) -> Self {
        let get = |key| crate::listen::read_setting(text, "persona", key);
        let lines = get("acknowledgements")
            .map(|v| v.split('|').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
            .unwrap_or_default();
        let ms = get("acknowledge_after_ms").and_then(|v| v.parse().ok()).unwrap_or(0);
        Self { lines, after: std::time::Duration::from_millis(ms), ..Default::default() }
    }

    fn on(&self) -> bool {
        !self.lines.is_empty() && !self.after.is_zero()
    }

    /// A line other than the last one said.
    fn pick(&self) -> String {
        let n = self.lines.len();
        let last = self.last.load(std::sync::atomic::Ordering::Relaxed);
        let seed = chrono::Utc::now().timestamp_subsec_nanos() as usize;
        let mut i = seed % n;
        if n > 1 && i == last {
            i = (i + 1) % n;
        }
        self.last.store(i, std::sync::atomic::Ordering::Relaxed);
        self.lines[i].clone()
    }
}

impl Planner {
    /// `apps` comes from the platform layer — scanning is OS-specific, so
    /// it lives behind PlatformProvider rather than here.
    pub fn new(
        bus: Arc<EventBus>,
        working: Arc<RwLock<WorkingMemory>>,
        apps: Vec<AppEntry>,
        recall: Arc<Mutex<RecallStore>>,
        long_term: Arc<Mutex<LongTermMemory>>,
        entities: Arc<Mutex<EntityStore>>,
        sentinel: Option<Arc<std::sync::Mutex<SentinelStore>>>,
    ) -> Self {
        info!("Planner: {} installed applications available", apps.len());
        Self {
            bus,
            working,
            apps,
            recall,
            long_term,
            entities,
            sentinel,
            awaiting: SharedAwaiting::default(),
            last_told: std::sync::Mutex::new(None),
            speaking: None,
            media: Media::default(),
            spared: own_process_tree(),
            last_opened: std::sync::Mutex::new(None),
            interrupted_at: std::sync::Mutex::new(None),
            unanswered: std::sync::Mutex::new(None),
            current: std::sync::Mutex::new(None),
            superseded: std::sync::Mutex::new(std::collections::HashSet::new()),
            before: std::sync::Mutex::new(None),
            heard: std::sync::Mutex::new(std::collections::VecDeque::new()),
            stopped: std::sync::Mutex::new(std::collections::VecDeque::new()),
            open_requests: std::sync::Mutex::new(std::collections::VecDeque::new()),
            heard_at: std::sync::Mutex::new(None),
            tried: std::sync::Mutex::new(Vec::new()),
            told: std::sync::Mutex::new(Vec::new()),
            steps_left: std::sync::Mutex::new(std::collections::VecDeque::new()),
            task: std::sync::atomic::AtomicBool::new(false),
            failed: std::sync::atomic::AtomicBool::new(false),
            failures: std::sync::atomic::AtomicUsize::new(0),
            heavy: std::sync::atomic::AtomicBool::new(false),
            helped: std::sync::Mutex::new(std::collections::HashSet::new()),
            helping: std::sync::Mutex::new(None),
            asked: std::sync::Mutex::new(None),
            agreed: std::sync::atomic::AtomicBool::new(false),
            launched: std::sync::Mutex::new(None),
            after_window: std::sync::Mutex::new(None),
            last_said: std::sync::Mutex::new(String::new()),
            summarising: std::sync::Mutex::new(None),
            steps: std::sync::atomic::AtomicUsize::new(0),
            acknowledge: crate::listen::config_text().map(|t| Acknowledge::from_config(&t)).unwrap_or_default(),
        }
    }

    pub fn with_media(mut self, media: Media) -> Self {
        self.media = media;
        self
    }

    /// Share whether MAVIS is speaking.
    pub fn with_speaking(mut self, speaking: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.speaking = Some(speaking);
        self
    }

    /// Share the permission gate's "question open" state, so the answer
    /// to a confirmation isn't planned as well.
    pub fn with_confirmations(mut self, awaiting: SharedAwaiting) -> Self {
        self.awaiting = awaiting;
        self
    }

    pub async fn run(&mut self) {
        let mut rx = self.bus.subscribe();
        info!("Planner: listening for events");
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let Err(e) = self.handle_event(event).await {
                        warn!("Planner error: {}", e);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    warn!("Planner lagged by {} events", n);
                }
            }
        }
        info!("Planner: shutting down");
    }

    async fn handle_event(&self, event: Event) -> anyhow::Result<()> {
        match event.event_type {
            EventType::UserIntent => {
                info!("Planner: received UserIntent — generating plan");
                self.plan_intent(event).await?;
            }
            EventType::WorkerResponse => {
                info!("Planner: received WorkerResponse");
                // Only the answer to the request waited on stops its "one
                // moment": a summary, or the answer to half a request the
                // user went on to finish, isn't it. Nor is a command chosen:
                // it may run for seconds before anything is said.
                let answers = event.payload["intent_id"].as_str().and_then(|id| uuid::Uuid::parse_str(id).ok());
                // Nor is what a look-up found: it's told after.
                let chose_command = matches!(event.payload["type"].as_str(), Some("command" | "web_result"));
                if !chose_command {
                    let mut waiting = self.acknowledge.waiting.lock().unwrap_or_else(|p| p.into_inner());
                    if answers.is_some() && *waiting == answers {
                        *waiting = None;
                    }
                }
                self.handle_worker_response(event).await?;
            }
            EventType::ActionComplete => self.action_done(&event).await,
            // Talking over MAVIS already stopped it; "stop" then means that.
            EventType::TtsInterrupt if event.source != "planner" && event.payload["pause"] != true => {
                *self.interrupted_at.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
            }
            // Something done goes on to the next part of the request; once
            // nothing is left, everything done is told together.
            // Facts from elsewhere (the mic is too quiet) are told alone.
            // The mic notice is never said into a conversation: it talked
            // over the user, and what they were saying was then dropped.
            EventType::Tell if event.payload["notice"] == "mic" && self.in_conversation() => {
                info!("Planner: mic notice held back — mid-conversation");
            }
            // A risky question is said in the gate's own words, and what would
            // run is shown too: the model's wording once hid what a command did.
            EventType::Tell if event.source == "permission_gate" && event.payload["say"].is_string() => {
                let say = event.payload["say"].as_str().unwrap_or_default();
                let show = event.payload["show"].as_str().filter(|s| !s.is_empty()).unwrap_or(say);
                // With the bubble up, it shows what would run instead.
                let plan = if crate::ui::bubble::ready() {
                    serde_json::json!([{"type": "say", "text": say}])
                } else {
                    serde_json::json!([{"type": "notify", "title": "MAVIS is asking", "message": show}, {"type": "say", "text": say}])
                };
                self.bus.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "planner".to_string(),
                    event_type: EventType::PlanReady,
                    payload: serde_json::json!({ "plan": plan }),
                });
                self.settled();
            }
            EventType::Tell if event.source != "executor" => {
                let fact = event.payload["fact"].as_str().unwrap_or_default().to_string();
                let said = self.last_said.lock().unwrap_or_else(|p| p.into_inner()).clone();
                self.report(&said, &fact).await;
            }
            EventType::Tell => {
                let fact = event.payload["fact"].as_str().unwrap_or_default().to_string();
                if fact.starts_with(AGREED) {
                    self.agreed.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let said = self.last_said.lock().unwrap_or_else(|p| p.into_inner()).clone();
                // A task goes on to its next step, whatever happened.
                if self.in_task() && !self.has_steps_left() {
                    self.task_next(&said, fact).await;
                    return Ok(());
                }
                self.told.lock().unwrap_or_else(|p| p.into_inner()).push(fact.clone());
                // A note means it didn't go as asked: the rest isn't done.
                if !fact.starts_with(DONE) || !self.next_step(&said).await {
                    let all = self.done_so_far(None);
                    self.report(&said, &all).await;
                }
            }
            // The window a launched app was waited on for has shown up.
            EventType::ContextUpdate if event.source != "file_watcher" => self.window_arrived(&event).await,
            _ => {}
        }
        Ok(())
    }

    async fn plan_intent(&self, event: Event) -> anyhow::Result<()> {
        let intent = event
            .payload
            .get("text")
            .and_then(|v| v.as_str())
            .or_else(|| event.payload.get("intent").and_then(|v| v.as_str()))
            .unwrap_or("unknown");
        // "MAVIS, …" (or a mishearing of it) is who it's said to, not what.
        let intent = match strip_address(intent) {
            // Only the name, however it was heard.
            "" => "Mavis.".to_string(),
            rest => without_name(rest),
        };
        let intent = intent.as_str();
        *self.heard_at.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::time::Instant::now());
        {
            let mut open = self.open_requests.lock().unwrap_or_else(|p| p.into_inner());
            open.push_back(event.id);
            if open.len() > 16 {
                open.pop_front();
            }
        }
        if is_stop(intent) {
            info!("Planner: \"stop\" — everything stops now");
            self.stop_everything(event.id);
            return Ok(());
        }
        // An answer to MAVIS's question carries on the request it was asked
        // for (a task waiting for a yes keeps what it's done so far).
        if !self.question_open() {
            // Something new said ends a task: its next step, if one is on
            // its way, isn't carried out.
            if self.in_task() {
                let task = *self.current.lock().unwrap_or_else(|p| p.into_inner());
                self.no_further(task);
            }
            *self.last_said.lock().unwrap_or_else(|p| p.into_inner()) = intent.to_string();
            self.steps.store(0, std::sync::atomic::Ordering::SeqCst);
            self.tried.lock().unwrap_or_else(|p| p.into_inner()).clear();
            self.told.lock().unwrap_or_else(|p| p.into_inner()).clear();
            self.task.store(false, std::sync::atomic::Ordering::SeqCst);
            self.failed.store(false, std::sync::atomic::Ordering::SeqCst);
            self.failures.store(0, std::sync::atomic::Ordering::SeqCst);
            self.agreed.store(false, std::sync::atomic::Ordering::SeqCst);
            self.drop_steps();
        }
        {
            let mut heard = self.heard.lock().unwrap_or_else(|p| p.into_inner());
            heard.push_back(intent.to_string());
            if heard.len() > HEARD_TURNS {
                heard.pop_front();
            }
        }
        let previous = self.current.lock().unwrap_or_else(|p| p.into_inner()).replace(event.id);
        *self.before.lock().unwrap_or_else(|p| p.into_inner()) = previous;
        // The orb thinks until this is answered.
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::UiStateChange,
            payload: serde_json::json!({ "state": "thinking" }),
        });
        // The rest of what's still being worked out: that answer is dropped.
        let before = self.unanswered.lock().unwrap_or_else(|p| p.into_inner()).replace(event.id);
        if let Some(before) = before.filter(|_| event.payload["continues"] == true) {
            info!("Planner: the rest of the last request — its answer will be dropped");
            self.superseded.lock().unwrap_or_else(|p| p.into_inner()).insert(before);
        }
        // It may answer an open question: kept open while it's worked out.
        self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).heard();

        let source = event
            .payload
            .get("source")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");

        let _ = source;
        let user_message = intent.to_string();

        let mut working_memory = self.build_working_memory(intent, event.id, None).await;
        // Pending system changes reach the model as news, told before the reply.
        if let Some(spoken) = self.sentinel_lead().await {
            info!("Planner: leading with pending system changes");
            working_memory.push(serde_json::json!({ "source": "news", "content": spoken.text }));
        }
        let targets = self.targets().await;
        // One call: the model replies, or calls one of the actions listed
        // from code. The system prompt lives in Python.
        let payload = serde_json::json!({
                "request_type": "chat",
                "text": intent,
                "intent_id": event.id.to_string(),
                "messages": [{"role": "user", "content": user_message}],
                // Replies are cut to three sentences after generation; this
                // is the backstop.
                "max_tokens": 128,
                // Lower than plain chat: choosing an action should be steady.
                "temperature": 0.3,
                "working_memory": working_memory,
                "actions": action_menu(self.question_open()),
                "apps": self.apps.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
                // What an app argument may be: installed apps and open windows.
                "targets": targets,
        });
        *self.asked.lock().unwrap_or_else(|p| p.into_inner()) = Some(payload.clone());
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::WorkerRequest,
            payload,
        });
        self.acknowledge_if_slow(event.id);
        Ok(())
    }

    /// Say a quick line if the answer to this request hasn't come by then.
    /// It's an aside: not part of the conversation the model sees.
    fn acknowledge_if_slow(&self, request: uuid::Uuid) {
        if !self.acknowledge.on() {
            return;
        }
        *self.acknowledge.waiting.lock().unwrap_or_else(|p| p.into_inner()) = Some(request);
        let acknowledge = self.acknowledge.clone();
        let speaking = self.speaking.clone();
        let bus = Arc::clone(&self.bus);
        tokio::spawn(async move {
            tokio::time::sleep(acknowledge.after).await;
            let still_waiting = *acknowledge.waiting.lock().unwrap_or_else(|p| p.into_inner()) == Some(request);
            let talking = speaking.is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst));
            if !still_waiting || talking {
                return;
            }
            let line = acknowledge.pick();
            info!("Planner: taking a while — \"{}\"", line);
            bus.publish(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "planner".to_string(),
                event_type: EventType::PlanReady,
                payload: serde_json::json!({ "plan": [{"type": "say", "text": line}], "aside": true }),
            });
        });
    }

    /// Carry out the action the model called (`line`; `call` is the call
    /// as it wrote it). What happened goes back to the model to tell.
    async fn carry_out(&self, line: &str, said: &str, call: &str) {
        // The same action again for one request: what's done is told.
        let again = {
            let mut tried = self.tried.lock().unwrap_or_else(|p| p.into_inner());
            // A task may run the same check again after changing something.
            let again = !self.in_task() && tried.iter().any(|t| t == line.trim());
            tried.push(line.trim().to_string());
            again
        };
        if again {
            let told = self.told.lock().unwrap_or_else(|p| p.into_inner()).join(" ");
            if !told.is_empty() {
                info!("Planner: \"{}\" was already done for this request — telling what's done", line);
                return self.report(said, &told).await;
            }
        }
        // Full screen for an app that isn't open: it's opened first, and
        // made full screen once its window is there. The model often left
        // the "open" out ("open Firefox … and full screen it").
        if let Some(app) = line.trim().strip_prefix("fullscreen ").map(str::trim) {
            let windows = self.working.read().await.open_windows.clone();
            if window_for(Some(app), &windows, &self.apps).is_none() && find_named_app(app, &self.apps).is_some() {
                info!("Planner: {} isn't open — opening it first", app);
                // Not tried yet: it runs after the opening.
                self.tried.lock().unwrap_or_else(|p| p.into_inner()).pop();
                self.steps_left.lock().unwrap_or_else(|p| p.into_inner()).push_front((line.to_string(), call.to_string()));
                let open = format!("open {}", app);
                return Box::pin(self.carry_out(&open, said, &open)).await;
            }
        }
        *self.launched.lock().unwrap_or_else(|p| p.into_inner()) = None;
        match self.action_plan(line, said).await {
            // A look-up goes on when its answer comes back.
            Ok(plan) if plan.is_null() && line.trim().starts_with("look_up_online ") => {}
            // A yes carries a task on: what it allowed runs, then the task.
            Ok(plan) if plan.is_null() && line.trim() == "confirm" => {}
            // Stop, a no, a look back: nothing follows them.
            Ok(plan) if plan.is_null() => {
                self.drop_steps();
                self.task.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(plan) => {
                *self.launched.lock().unwrap_or_else(|p| p.into_inner()) = launched_app(&plan, &self.apps);
                self.bus.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "planner".to_string(),
                    event_type: EventType::PlanReady,
                    // What they said goes with it, for the question bubble.
                    payload: serde_json::json!({ "plan": with_tell(plan, line.trim()), "did": call.trim(), "said": said }),
                });
            }
            // Already so ("already on workspace 2") is a part done: the rest
            // of the request goes on. It stopped the rest before.
            Err(fact) if already_so(&fact) && self.has_steps_left() => {
                self.told.lock().unwrap_or_else(|p| p.into_inner()).push(fact);
                Box::pin(self.next_step(said)).await;
            }
            // In a task, the model hears why and may try another way.
            Err(fact) if self.in_task() => self.task_next(said, fact).await,
            // What was done before it is told with it; the rest isn't done.
            Err(fact) => {
                let all = self.done_so_far(Some(&fact));
                self.report(said, &all).await
            }
        }
    }

    /// Start the next part of the request, if any is left. After an app
    /// was launched, it waits for the app's window first.
    async fn next_step(&self, said: &str) -> bool {
        let Some((step, call)) = self.steps_left.lock().unwrap_or_else(|p| p.into_inner()).pop_front() else {
            return false;
        };
        let launched = self.launched.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(app) = launched {
            let windows = self.working.read().await.open_windows.clone();
            if window_for(Some(&app), &windows, &self.apps).is_none() {
                info!("Planner: waiting for {}'s window before \"{}\"", app, step);
                let until = std::time::Instant::now() + WINDOW_WAIT;
                *self.after_window.lock().unwrap_or_else(|p| p.into_inner()) = Some((app, (step, call), until));
                return true;
            }
        }
        info!("Planner: next part of the request — \"{}\"", step);
        self.carry_out(&step, said, &call).await;
        true
    }

    /// A window list came in: the step waiting for an app's window runs
    /// once it's there, or once the wait is over (then it's told it isn't).
    async fn window_arrived(&self, event: &Event) {
        let windows: Vec<WindowInfo> = serde_json::from_value(event.payload["open_windows"].clone()).unwrap_or_default();
        let ready = {
            let mut waiting = self.after_window.lock().unwrap_or_else(|p| p.into_inner());
            let due = waiting.as_ref().is_some_and(|(app, _, until)| {
                std::time::Instant::now() >= *until || window_for(Some(app), &windows, &self.apps).is_some()
            });
            if due { waiting.take() } else { None }
        };
        if let Some((_, (step, call), _)) = ready {
            // The context engine stores this list too, maybe after this runs.
            self.working.write().await.open_windows = windows;
            let said = self.last_said.lock().unwrap_or_else(|p| p.into_inner()).clone();
            info!("Planner: next part of the request — \"{}\"", step);
            self.carry_out(&step, &said, &call).await;
        }
    }

    /// The root service built from MAVIS's own code, updated first when it's
    /// older: they're told why the password is asked.
    async fn root_service_current(&self) -> Result<(), String> {
        let stale = !matches!(
            crate::privileged::ask(&crate::privileged::Request::Build).await,
            Ok(reply) if reply.ok && reply.said == crate::privileged::build()
        );
        if !stale {
            return Ok(());
        }
        info!("Planner: the root service is older than MAVIS — updating it");
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::PlanReady,
            payload: serde_json::json!({ "plan": [{"type": "say", "text": "My root service is older than me, so I'm updating it first. It needs your password once."}], "aside": true }),
        });
        crate::privileged::up_to_date()
            .await
            .map(|_| ())
            .map_err(|e| format!("Nothing ran: the root service is older than MAVIS and wasn't updated: {}. Tell them.", e))
    }

    /// What a look-up online found goes to the model to answer from, in
    /// words; in a task, it's that task's next step.
    async fn looked_up(&self, payload: &serde_json::Value) {
        let asked = payload["intent_id"].as_str().and_then(|id| uuid::Uuid::parse_str(id).ok());
        if asked.is_some() && asked != *self.current.lock().unwrap_or_else(|p| p.into_inner()) {
            info!("Planner: a look-up for an earlier request came back — dropped");
            return;
        }
        let said = self.last_said.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let fact = looked_up_fact(payload);
        let found = payload["text"].as_str().is_some_and(|t| !t.trim().is_empty());
        // What a page says is written by whoever wrote the page: it's told,
        // never acted on. A task that looked something up ends here, and
        // what was found is said, rather than picking a next step from it.
        if self.in_task() {
            self.task.store(false, std::sync::atomic::Ordering::SeqCst);
            self.drop_steps();
        }
        if found && self.has_steps_left() {
            self.told.lock().unwrap_or_else(|p| p.into_inner()).push(fact);
            self.next_step(&said).await;
            return;
        }
        // Told in words by the quick model: the answer is in what was
        // found. Handed to the work model, it took 10–18 seconds (loading
        // it, then thinking); with actions offered, the quick model once
        // opened a video search instead of answering.
        let fact = self.done_so_far(Some(&fact));
        self.report(&said, &fact).await;
    }

    /// A web search in the browser, for the user to read. Sent as a bare
    /// "search" step, it reached the executor unresolved and never opened.
    async fn web_search(&self, query: &str) -> serde_json::Value {
        let mut plan = serde_json::json!([{"type": "search", "query": query, "app": null}]);
        resolve_media(&mut plan, &self.apps, &self.media).await;
        plan
    }

    /// What they said just now and in their last few requests.
    fn said_lately(&self, said: &str) -> String {
        let heard = self.heard.lock().unwrap_or_else(|p| p.into_inner());
        heard.iter().map(String::as_str).chain([said]).collect::<Vec<_>>().join(" ")
    }

    /// Nothing more for this request: whatever still comes for it is dropped.
    fn no_further(&self, request: Option<uuid::Uuid>) {
        let Some(request) = request else { return };
        let mut stopped = self.stopped.lock().unwrap_or_else(|p| p.into_inner());
        stopped.push_back(request);
        if stopped.len() > 16 {
            stopped.pop_front();
        }
    }

    fn in_task(&self) -> bool {
        self.task.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn has_steps_left(&self) -> bool {
        !self.steps_left.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
    }

    /// A task's step is done (or failed): the work model sees everything so
    /// far and picks the next step, or answers when it's finished or stuck.
    async fn task_next(&self, said: &str, fact: String) {
        let step = self.steps.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let all = {
            let mut told = self.told.lock().unwrap_or_else(|p| p.into_inner());
            told.push(fact);
            latest(&all_told(&told), TASK_NOTE_BYTES)
        };
        if step >= TASK_STEPS {
            info!("Planner: task stopped after {} steps", step);
            self.task.store(false, std::sync::atomic::Ordering::SeqCst);
            let fact = format!(
                "{} You stopped there, after {} steps. Tell them what's done and what's still left.",
                all, step
            );
            return self.report(said, &fact).await;
        }
        // Small jobs stay with the quick model until two steps have failed.
        let quick = !self.heavy.load(std::sync::atomic::Ordering::SeqCst)
            && self.failures.load(std::sync::atomic::Ordering::SeqCst) < 2;
        info!("Planner: task step {} done — the {} model picks the next", step, if quick { "quick" } else { "work" });
        let note = format!(
            "[Not from the user. They asked: \"{}\". What has happened so far: {} If any of it is still to do, call the next step now; try another way if a step failed, but never with root (sudo) and never by deleting anything. If it's all done, or it can't be done, tell them in your own words what you did and how it went.]",
            said, all
        );
        let working_memory = self.build_working_memory("", uuid::Uuid::new_v4(), None).await;
        let request = self.current.lock().unwrap_or_else(|p| p.into_inner()).map(|id| id.to_string());
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::WorkerRequest,
            payload: serde_json::json!({
                "request_type": "chat",
                "text": said,
                "intent_id": request,
                "task": true,
                "model": if quick { "quick" } else { "work" },
                "messages": [{"role": "user", "content": note}],
                "max_tokens": 160,
                "temperature": 0.3,
                "working_memory": working_memory,
                "actions": action_menu(self.question_open()),
                "apps": self.apps.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
                "targets": self.targets().await,
            }),
        });
    }

    /// Forget the parts of the request not yet done.
    fn drop_steps(&self) {
        self.steps_left.lock().unwrap_or_else(|p| p.into_inner()).clear();
        self.after_window.lock().unwrap_or_else(|p| p.into_inner()).take();
    }

    /// Everything told for this request, with `last` (a failure) after it.
    /// What wasn't reached is dropped: it's only told what really ran.
    fn done_so_far(&self, last: Option<&str>) -> String {
        self.drop_steps();
        let mut told = self.told.lock().unwrap_or_else(|p| p.into_inner()).clone();
        told.extend(last.map(String::from));
        all_told(&told)
    }

    /// The plan for the model's "DO <action>": actions, Null when it was
    /// handled here, or the fact of why it can't be done, never a guess.
    async fn action_plan(&self, line: &str, said: &str) -> Step {
        let record = |text: String| Err(format!("From the system's record: {}", text));
        // "volume_set <80>." still means 80: the model copies the menu's form.
        let line = line.trim().trim_end_matches(['.', '!']);
        let (name, arg) = match line.split_once(' ') {
            Some((n, a)) => (n, a.trim().trim_matches(['"', '<', '>'])),
            None => (line, ""),
        };
        let Some(action) = ACTIONS.iter().find(|a| a.name == name) else {
            return Err(format!("Nothing was done: \"{}\" isn't one of your actions. Ask what they want.", line));
        };
        if action.args.is_empty() != arg.is_empty() {
            return Err(format!("Nothing was done: \"{}\" isn't a form your actions take. Ask what they want.", line));
        }
        // An app or site the user never mentioned is the model's invention,
        // unless it's the one MAVIS just opened ("close what you opened").
        let just_opened = self
            .last_opened
            .lock()
            .ok()
            .and_then(|n| n.clone())
            .is_some_and(|name| name.eq_ignore_ascii_case(arg));
        let lately = self.said_lately(said);
        // An app named a moment ago isn't asked for by whatever is said
        // next ("never mind that").
        let english = crate::listen::setting("stt", "language").is_none_or(|l| l == "en");
        if matches!(name, "open" | "open_website") && english && !asks_to_open(said, arg, &self.apps) {
            info!("Planner: model chose \"{}\", which they didn't ask to open — ignored", line);
            return Err("Nothing was opened: they didn't ask to open anything. Answer what they said.".into());
        }
        if name == "run_command" && reaches_own_socket(arg) {
            info!("Planner: model chose a command that talks to MAVIS's own sockets — refused");
            return Err("Nothing ran: commands never talk to your own services; use your actions for that.".into());
        }
        if name == "run_command" && ends_mavis(arg) {
            info!("Planner: model chose a command that would end MAVIS itself — refused");
            return Err("Nothing ran: that command would end you yourself. You never stop your own processes; tell them they can close you with your key.".into());
        }
        if action.names_target && !just_opened && !grounded(arg, &lately, &self.apps) {
            info!("Planner: model chose \"{}\", naming something never said — ignored", line);
            return Err(format!("Nothing was done: they never named {}. Ask which one they mean.", arg));
        }
        // Only what they asked about goes to the Trash: the file, or the
        // folder it's in, has to be something they named.
        if name == "trash" && !asked_for(arg, &lately) {
            info!("Planner: model chose \"{}\", which they never asked about — refused", line);
            return Err(format!(
                "Nothing was moved: they never named {} or the folder it's in. Tell them what you'd move and why, and let them say.",
                arg
            ));
        }
        if let Some(op) = action.op {
            // Setting what already is changes nothing; say so instead.
            let state = crate::system::state::read().await;
            if let Some(fact) = crate::system::state::already(op, arg.parse::<u64>().ok(), &state) {
                return Err(fact);
            }
            return match (arg.parse::<u64>(), action.args) {
                (Ok(n), "<0-100>") if n <= 100 => Ok(serde_json::json!([{"type": "system", "op": op, "value": n}])),
                (_, "<0-100>") => Err("Nothing changed: a level has to be between 0 and 100.".into()),
                (_, "<seconds>") => match arg.trim().trim_start_matches('+').trim_end_matches('s').trim().parse::<i64>() {
                    Ok(seconds) if seconds != 0 => Ok(serde_json::json!([{"type": "system", "op": op, "seconds": seconds}])),
                    _ => Err("Nothing moved: say how many seconds, with a minus to go back.".into()),
                },
                _ => Ok(serde_json::json!([{"type": "system", "op": op}])),
            };
        }
        let windows = {
            let wm = self.working.read().await;
            with_focus(&wm.open_windows, wm.active_window.as_ref())
        };
        match name {
            "open" | "open_website" => {
                let target = app_for_website(arg, said, &self.apps).unwrap_or(arg);
                let plan = open_plan(target, &self.apps)?;
                if let Some(app) = launched_app(&plan, &self.apps) {
                    if let Ok(mut last) = self.last_opened.lock() {
                        *last = Some(app);
                    }
                }
                Ok(plan)
            }
            "close" => close_target(arg, &windows, &self.apps, &self.spared),
            "bluetooth_connect" | "bluetooth_disconnect" | "bluetooth_forget" => {
                let devices = crate::system::state::paired_devices().await;
                let names: Vec<&str> = devices.iter().map(|(_, n)| n.as_str()).collect();
                let known = if names.is_empty() { "none are paired".to_string() } else { format!("the paired ones are {}", names.join(", ")) };
                let Some((address, device)) = crate::system::state::device_named(arg, &devices) else {
                    return Err(format!("Nothing was done: no paired Bluetooth device is called \"{}\"; {}.", arg, known));
                };
                // A device nobody mentioned is the model's guess.
                if !crate::system::state::names_device(said, device) {
                    info!("Planner: model chose \"{}\", a device never named — ignored", line);
                    return Err(format!("Nothing was done: they never said which device. Ask which one they mean; {}.", known));
                }
                let connected = crate::system::state::read().await.bluetooth.map(|b| b.1).unwrap_or_default();
                let is_connected = connected.iter().any(|c| c == device);
                match (name, is_connected) {
                    ("bluetooth_connect", true) => Err(format!("Nothing was done: {} is already connected.", device)),
                    ("bluetooth_disconnect", false) => Err(format!("Nothing was done: {} isn't connected.", device)),
                    // Told by its real name, not the misheard one the model wrote.
                    _ => {
                        let did = match name {
                            "bluetooth_connect" => format!("connected {}", device),
                            "bluetooth_disconnect" => format!("disconnected {}", device),
                            _ => format!("removed {} from the paired devices", device),
                        };
                        Ok(serde_json::json!([
                            {"type": "system", "op": name, "address": address, "device": device},
                            {"type": "note", "text": format!("You have just {} for them.", did)}
                        ]))
                    }
                }
            }
            "close_focused" => close_plan(close_app(None, &windows, &self.apps, &self.spared)),
            "close_last_opened" => match self.last_opened.lock().ok().and_then(|n| n.clone()) {
                Some(app) => close_target(&app, &windows, &self.apps, &self.spared),
                None => Err("Nothing was closed: you haven't opened anything yet.".into()),
            },
            "workspace" => match arg.parse::<u64>() {
                Ok(n) if self.working.read().await.active_workspace == Some(n) => {
                    Err(format!("Nothing was done: the user is already on workspace {}.", n))
                }
                Ok(n) if n >= 1 => Ok(serde_json::json!([{"type": "workspace", "index": n}])),
                _ => Err("Nothing changed: no workspace number was given. Ask which one.".into()),
            },
            "fullscreen" => fullscreen_plan(Some(arg), &windows, &self.apps),
            "move_to_workspace" => {
                let (number, app) = match arg.split_once(' ') {
                    Some((n, a)) => (n, Some(a.trim()).filter(|a| !a.is_empty())),
                    None => (arg, None),
                };
                let Ok(index) = number.parse::<u64>() else {
                    return Err("Nothing changed: no workspace number was given. Ask which one.".into());
                };
                if let Some(app) = app.filter(|a| !just_opened && !grounded(a, &lately, &self.apps)) {
                    return Err(format!("Nothing was done: they never named {}. Ask which one they mean.", app));
                }
                match (window_for(app, &windows, &self.apps).and_then(|w| w.id), app) {
                    (Some(id), _) => Ok(serde_json::json!([{"type": "move_to_workspace", "window": id, "index": index}])),
                    (None, None) => Err("Nothing changed: you can't tell which window they mean.".to_string()),
                    // Not open yet: opened there.
                    (None, Some(t)) => match open_plan(t, &self.apps) {
                        Ok(open) => {
                            if let Some(name) = launched_app(&open, &self.apps) {
                                if let Ok(mut last) = self.last_opened.lock() {
                                    *last = Some(name);
                                }
                            }
                            let mut plan = vec![serde_json::json!({"type": "workspace", "index": index})];
                            plan.extend(open.as_array().cloned().unwrap_or_else(|| vec![open.clone()]));
                            plan.push(serde_json::json!({"type": "note", "text": format!("{}open {} on workspace {}.", DONE, t, index)}));
                            Ok(serde_json::Value::Array(plan))
                        }
                        Err(_) => Err(format!("Nothing changed: {} isn't open.", t)),
                    },
                }
            }
            "fullscreen_focused" => fullscreen_plan(None, &windows, &self.apps),
            "play" | "search" => {
                let (query, on) = match arg.rsplit_once(" on ") {
                    Some((q, o)) => (q.trim(), Some(o.trim())),
                    None => (arg, None),
                };
                // A site or app the user never named falls back to the usual one.
                let on = on.filter(|o| grounded(o, &lately, &self.apps));
                // A search in no site is a web search, not the usual video site.
                if name == "search" && on.is_none() {
                    return Ok(self.web_search(query).await);
                }
                let app = on.and_then(|o| find_named_app(o, &self.apps));
                let mut plan = serde_json::json!([{
                    "type": "play",
                    "query": query,
                    "app": app.map(|a| a.name.clone()),
                    "on": if app.is_none() { on } else { None },
                    "search_only": name == "search",
                }]);
                resolve_media(&mut plan, &self.apps, &self.media).await;
                Ok(plan)
            }
            "web_search" => Ok(self.web_search(arg).await),
            // Its result comes back from the worker, and is told then.
            "look_up_online" => {
                let request = self.current.lock().unwrap_or_else(|p| p.into_inner()).map(|id| id.to_string());
                // Nothing about this computer goes out: the model put local
                // names (a network's, say) into searches.
                let state = crate::system::state::read().await;
                let arg = &without_private(arg, &private_words(&state));
                if arg.trim().is_empty() {
                    return Err("Nothing was looked up: that's about this computer, which is never searched for online. Answer from your notes, or find out with a command.".into());
                }
                info!("Planner: looking up online ({} words)", arg.split_whitespace().count());
                self.bus.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "planner".to_string(),
                    event_type: EventType::WorkerRequest,
                    payload: serde_json::json!({ "request_type": "web", "query": arg, "intent_id": request }),
                });
                Ok(serde_json::Value::Null)
            }
            // Its result is told when it's known.
            "undo" => Ok(serde_json::json!([{"type": "undo"}])),
            "plan" => Ok(serde_json::json!([{"type": "plan", "text": arg.trim()}])),
            "trash" => Ok(serde_json::json!([{"type": "trash", "path": arg.trim()}])),
            "stop" => {
                self.stop();
                Ok(serde_json::Value::Null)
            }
            // The question may have timed out while the answer was worked out.
            "confirm" | "cancel" if !self.question_open() => {
                let lapsed = self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).lapsed();
                Err(match lapsed {
                    // Named: without it, the model guessed what had been asked.
                    Some(question) => format!(
                        "Nothing was done: you asked them {}, but it had timed out before they answered. They can ask for it again.",
                        question
                    ),
                    None => "Nothing was done: there's no question of yours waiting for an answer.".into(),
                })
            }
            "confirm" | "cancel" => {
                self.bus.publish(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "planner".to_string(),
                    event_type: EventType::Confirmation,
                    payload: serde_json::json!({ "approved": name == "confirm" }),
                });
                Ok(serde_json::Value::Null)
            }
            "find_space" => {
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
                let root = match crate::safety::files::target(arg, &home) {
                    Ok(root) if root.starts_with(crate::safety::risk::resolved(&home)) => root,
                    _ => return Err(format!("Nothing looked up: {} isn't a folder in their home folder.", arg)),
                };
                let home = crate::safety::risk::resolved(&home);
                let found = tokio::task::spawn_blocking(move || crate::safety::files::removable_in(&root, &home, 10))
                    .await
                    .unwrap_or_default();
                if found.is_empty() {
                    return record("nothing there is a cache, build output or an old download.".into());
                }
                let home = crate::safety::risk::resolved(&std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default());
                let lines: Vec<String> = found
                    .iter()
                    .map(|(path, bytes, why)| {
                        let shown = path.strip_prefix(&home).map(|p| format!("~/{}", p.display())).unwrap_or_else(|_| path.display().to_string());
                        format!("{} ({} MB): {}", shown, bytes >> 20, why)
                    })
                    .collect();
                record(format!("these could go, biggest first; nothing has been moved. Tell them, and let them choose: {}", lines.join("; ")))
            }
            "system_changes" => match arg.parse::<u64>() {
                Ok(days) => match self.sentinel_answer(Some(days)).await {
                    Some(text) => record(text),
                    None => Err("Nothing to tell: you aren't watching the system right now.".into()),
                },
                Err(_) => Err("Nothing looked up: no number of days was given. Ask over how many days.".into()),
            },
            "check_system" => record(crate::system::machine::check().await),
            "back_up_memory" => {
                let folder = crate::memory::backup::folder(crate::listen::setting("backup", "folder").as_deref());
                let made = tokio::task::spawn_blocking(move || {
                    crate::memory::backup::back_up(&crate::memory::backup::memory_dir(), &folder, crate::memory::backup::passphrase().as_deref())
                })
                .await;
                match made {
                    Ok(Ok(file)) => record(format!("Memory backed up to {}.", file.display())),
                    Ok(Err(e)) => Err(format!("No backup was made: {:#}.", e)),
                    Err(e) => Err(format!("No backup was made: {}.", e)),
                }
            }
            // Like a page online, the news is told, never acted on: a task
            // that reads it ends here.
            "read_news" => {
                self.task.store(false, std::sync::atomic::Ordering::SeqCst);
                self.drop_steps();
                match crate::privileged::packages::news::read().await {
                    Ok(news) => Err(news),
                    Err(e) => Err(format!("No news was read: {}. Tell them.", e)),
                }
            }
            "list_snapshots" if crate::privileged::available() && self.root_service_current().await.is_err() => {
                Err("Nothing was listed: the root service is older than MAVIS and couldn't be updated.".into())
            }
            "list_snapshots" => match crate::privileged::ask(&crate::privileged::Request::SnapshotList).await {
                Ok(reply) => record(reply.said),
                Err(e) => Err(format!("Nothing was listed: {}.", e)),
            },
            "update_system" | "install_packages" | "remove_packages" | "make_snapshot" | "delete_snapshot" => {
                if !crate::privileged::available() {
                    return Err(NO_ROOT_SERVICE.to_string());
                }
                self.root_service_current().await?;
                let names: Vec<String> = arg.split(|c: char| c.is_whitespace() || c == ',').filter(|n| !n.is_empty()).map(String::from).collect();
                // Taking things away after a failed step is never the model's own idea.
                let takes_away = matches!(action.name, "remove_packages" | "delete_snapshot");
                if takes_away && self.failed.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(AFTER_FAILURE.to_string());
                }
                let step = match action.name {
                    // Read first: nothing waiting means nothing runs; anything risky is asked.
                    "update_system" => match crate::privileged::ask(&crate::privileged::Request::PreviewUpdate).await {
                        Ok(reply) if reply.ok && reply.pending.is_empty() && !reply.stale => return record(reply.said),
                        Ok(reply) if reply.ok => {
                            let risks = crate::privileged::packages::updates::risks_now(&reply.pending, &reply.roles);
                            info!("Planner: {} {} risks found", reply.said, risks.len());
                            serde_json::json!({"type": "root", "op": "update", "risks": crate::privileged::packages::updates::described(&risks)})
                        }
                        // Unread, it's asked: what it would change isn't known.
                        Ok(reply) => serde_json::json!({"type": "root", "op": "update", "risks": [format!("Unknown: {}", reply.said)]}),
                        Err(e) => return Err(format!("Nothing ran: {}.", e)),
                    },
                    "install_packages" => serde_json::json!({"type": "root", "op": "install", "packages": names}),
                    "make_snapshot" => serde_json::json!({"type": "root", "op": "snapshot_create", "comment": arg.trim()}),
                    "delete_snapshot" => serde_json::json!({"type": "root", "op": "snapshot_delete", "name": arg.trim()}),
                    // Asked with everything that would go, as the package manager says.
                    _ => {
                        let preview = crate::privileged::Request::PreviewRemove { packages: names.clone() };
                        match crate::privileged::ask(&preview).await {
                            Ok(reply) if reply.ok => serde_json::json!({"type": "root", "op": "remove", "packages": names, "approved": reply.names}),
                            Ok(reply) => return Err(reply.said),
                            Err(e) => return Err(format!("Nothing was removed: {}.", e)),
                        }
                    }
                };
                let request = crate::privileged::request_for(&step).map_err(|e| format!("Nothing ran: {}.", e))?;
                // Changes are shown in a terminal as they run, so it's plain what changed.
                let mut step = step;
                if request.shown() {
                    match terminal_for(&self.apps, &windows) {
                        Some(terminal) => step["terminal"] = serde_json::json!(terminal),
                        None => return Err("Nothing ran: changes to packages and snapshots are shown in a terminal, and no terminal app was found.".into()),
                    }
                }
                // Timeshift's own app opens afterwards, showing what changed.
                let shows_snapshots = matches!(action.name, "make_snapshot" | "delete_snapshot");
                match snapshot_app(crate::privileged::snapshots::Tool::detect(), &self.apps).filter(|_| shows_snapshots) {
                    Some(app) => Ok(serde_json::json!([step, app])),
                    None => Ok(serde_json::json!([step])),
                }
            }
            "pending_updates" => record(waiting_updates().await),
            "update_details" => match self.sentinel_answer(None).await {
                Some(text) => record(text),
                None => Err("Nothing to tell: you aren't watching the system right now.".into()),
            },
            "user_history" => {
                let days = arg.parse::<u64>().unwrap_or(1).clamp(1, 365);
                self.answer_from_memory(said, days).await;
                Ok(serde_json::Value::Null)
            }
            "remember" => {
                if !restates(arg, said) {
                    info!("Planner: model wanted to remember \"{}\", which wasn't said", arg);
                    return Err("Nothing was stored: the fact you chose wasn't what they said. Ask what to remember.".into());
                }
                let stored = self.recall.lock().await.remember(arg, &chrono::Utc::now().to_rfc3339());
                match stored {
                    Ok(()) => Ok(serde_json::json!([])),
                    Err(e) => Err(format!("Nothing was stored: {}", e)),
                }
            }
            // Its output is told once it has run.
            "run_command" => {
                let command = with_root(arg);
                if !crate::safety::risk::small_job(&command) {
                    self.heavy.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                // After a failed step, the model went on to sudo by itself.
                let root = crate::safety::risk::needs_root(&command);
                if root && self.failed.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(AFTER_FAILURE.to_string());
                }
                if let Some(why) = package_job(&command) {
                    return Err(why);
                }
                // Partway through a job, nothing is changed until they've
                // heard the plan and agreed: in the job that wiped a home
                // folder, what was meant and what ran were never compared.
                let shell = serde_json::json!({"type": "shell", "command": command});
                let changes = matches!(crate::safety::risk::assess(&shell).verdict, crate::safety::risk::Verdict::Confirm);
                let underway = self.steps.load(std::sync::atomic::Ordering::SeqCst) > 0;
                if changes && underway && !self.agreed.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(PLAN_FIRST.to_string());
                }
                Ok(serde_json::json!([{"type": "shell", "command": command, "description": command}]))
            }
            "user_name" => {
                // Only a name they actually said, as they said it; spelled
                // out, the spelling ("Manov. M-A-N-A-V" is Manav).
                let name = said
                    .split(|c: char| !c.is_alphabetic() && c != '\'' && c != '-')
                    .find(|w| w.eq_ignore_ascii_case(arg))
                    .map(str::to_string);
                let close = |word: &str| edit_distance(&word.to_lowercase(), &arg.replace(['-', '.'], "").to_lowercase()) <= (word.len() / 4).max(1);
                let name = match spelled(said) {
                    Some(word) if close(&word) => Some(word),
                    _ => name,
                };
                let stored = match name {
                    Some(name) => {
                        let mut name = name.to_lowercase();
                        if let Some(first) = name.get_mut(0..1) {
                            first.make_ascii_uppercase();
                        }
                        self.working.write().await.set_user_name(name)
                    }
                    None => false,
                };
                if stored {
                    Ok(serde_json::json!([]))
                } else {
                    Err("Nothing was stored: that isn't a name they said. Ask what to call them.".into())
                }
            }
            _ => Err(format!("Nothing was done: you can't {} yet.", action.what)),
        }
    }

    /// An action has run. Its result is told when it failed, or when it is
    /// undo's, whose result isn't known until it runs.
    async fn action_done(&self, event: &Event) {
        let p = &event.payload;
        let kind = p["action_type"].as_str().unwrap_or_default();
        let ok = p["success"].as_bool().unwrap_or(true);
        let said = self.last_said.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let fact = match (kind, ok) {
            ("say" | "notify" | "tell", _) => return,
            ("undo", true) => format!("Undo ran: {}", p["output"].as_str().unwrap_or_default()),
            // What a command printed, or why it failed: the model answers
            // from it, or tries another command, a few times at most.
            ("shell", _) => {
                let command = p["description"].as_str().unwrap_or_default();
                let printed = if ok { p["output"].as_str() } else { p["error"].as_str() }.unwrap_or_default();
                let printed = crate::util::truncate_bytes(printed.trim(), COMMAND_OUTPUT_BYTES);
                // grep and pacman -Qu end with 1 when there's nothing to list.
                let found_nothing = !ok && printed.strip_prefix("exit ").is_some_and(|rest| rest.trim_end_matches(':').trim().parse::<u8>().is_ok());
                let fact = match (ok, printed.is_empty()) {
                    _ if found_nothing => format!(
                        "The command `{}` printed nothing and ended with {}. For a search or a list, that means nothing matched.",
                        command, printed.trim_end_matches(':')
                    ),
                    (true, true) => format!("The command `{}` ran and printed nothing.", command),
                    (true, false) => format!("The command `{}` printed:\n{}", command, printed),
                    (false, _) => format!("The command `{}` failed: {}", command, printed),
                };
                // A spoken name is often heard or written a little off: the
                // closest names in the home folder go with the failure.
                let fact = if printed.contains("No such file or directory") {
                    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
                    let missing = missing_names(printed, command);
                    let found = tokio::task::spawn_blocking(move || like_named(&missing, &home)).await.unwrap_or_default();
                    if found.is_empty() {
                        format!("{} Nothing in their home folder has a name like it.", fact)
                    } else {
                        format!(
                            "{} The name may have been misheard; in their home folder, these have a name like it: {}. Use the one that fits.",
                            fact,
                            found.join(", ")
                        )
                    }
                } else {
                    fact
                };
                // The help read for a failure goes with that failure.
                let fact = match self.helping.lock().unwrap_or_else(|p| p.into_inner()).take() {
                    Some(failure) => format!("{}\nIts own help, `{}`:\n{}", failure, command, printed),
                    None => fact,
                };
                // A root command that failed may have been a password box
                // they closed: it isn't tried again another way.
                let as_root = crate::safety::risk::needs_root(command);
                if !ok && !found_nothing {
                    self.failed.store(true, std::sync::atomic::Ordering::SeqCst);
                    self.failures.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                // Used wrongly: the program's own help is read before the
                // next try, once a task, so options aren't guessed again.
                if !ok && self.in_task() && misused(printed) {
                    if let Some(help) = self.help_for(command) {
                        *self.helping.lock().unwrap_or_else(|p| p.into_inner()) = Some(fact);
                        info!("Planner: `{}` was used wrongly — reading `{}`", command, help);
                        self.bus.publish(Event {
                            id: uuid::Uuid::new_v4(),
                            timestamp: chrono::Utc::now(),
                            source: "planner".to_string(),
                            event_type: EventType::PlanReady,
                            payload: serde_json::json!({ "plan": [{"type": "shell", "command": help}] }),
                        });
                        return;
                    }
                }
                // A password box was answered when it says how it was used.
                let as_root = as_root && !misused(printed);
                if self.in_task() && !self.has_steps_left() && (ok || !as_root) {
                    self.task_next(&said, fact).await;
                    return;
                }
                self.task.store(false, std::sync::atomic::Ordering::SeqCst);
                // One part of several: the next part runs, and this is told
                // with the rest at the end.
                if ok && self.has_steps_left() {
                    self.told.lock().unwrap_or_else(|p| p.into_inner()).push(fact);
                    self.next_step(&said).await;
                    return;
                }
                let fact = self.done_so_far(Some(&fact));
                let step = self.steps.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                self.report_with(&said, &fact, step < MAX_STEPS && (ok || !as_root)).await;
                return;
            }
            // What the root service did, or why not, in its own words.
            ("root", _) => {
                let said = if ok { p["output"].as_str() } else { p["error"].as_str() }.unwrap_or_default();
                if !ok {
                    self.failed.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                format!("The root service: {}", said)
            }
            (_, true) => return,
            (_, false) => {
                let reason = p["error"].as_str().unwrap_or_default().lines().next().unwrap_or_default().to_string();
                format!("That didn't work, so it didn't happen: {}", crate::util::truncate_bytes(&reason, 160))
            }
        };
        if self.in_task() {
            return self.task_next(&said, fact).await;
        }
        let fact = self.done_so_far(Some(&fact));
        self.report(&said, &fact).await;
    }

    /// `<program> --help` for a command's program, if this task hasn't
    /// read it yet.
    fn help_for(&self, command: &str) -> Option<String> {
        let program = crate::safety::risk::first_program(command)?;
        if !program.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c)) {
            return None;
        }
        self.helped.lock().unwrap_or_else(|p| p.into_inner()).insert(program.clone()).then(|| format!("{} --help", program))
    }

    /// Once enough of the conversation has left the recent turns, have the
    /// model fold it into the running summary. One request at a time.
    async fn maybe_summarise(&self) {
        let (summary, lines) = {
            let wm = self.working.read().await;
            if wm.earlier.len() < SUMMARISE_AT {
                return;
            }
            (wm.summary.clone(), wm.earlier.iter().cloned().collect::<Vec<_>>())
        };
        {
            let mut busy = self.summarising.lock().unwrap_or_else(|p| p.into_inner());
            if busy.is_some() {
                return;
            }
            *busy = Some(lines.len());
        }
        info!("Planner: summarising {} earlier lines", lines.len());
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::WorkerRequest,
            payload: serde_json::json!({
                "request_type": "summarise",
                "summary": summary,
                "lines": lines,
            }),
        });
    }

    /// Have the model tell what happened, in its own words.
    async fn report(&self, said: &str, fact: &str) {
        self.report_with(said, fact, false).await;
    }

    /// As `report`; with `tools`, the model may act again instead (another
    /// command after one that failed or didn't show enough).
    async fn report_with(&self, said: &str, fact: &str, tools: bool) {
        info!("Planner: telling the outcome — {}", crate::util::truncate_bytes(fact, 200));
        // What to say is known now and its wording takes a second: no "one
        // moment" in front of it.
        *self.acknowledge.waiting.lock().unwrap_or_else(|p| p.into_inner()) = None;
        // The conversation as it stands, then the fact as the last message,
        // so it's what gets answered rather than the user's last question.
        let working_memory = self.build_working_memory("", uuid::Uuid::new_v4(), None).await;
        let note = format!("[Not from the user. Tell them, in your own words: {}]", fact);
        // The request this tells about: its answer ends "one moment".
        let request = self.current.lock().unwrap_or_else(|p| p.into_inner()).map(|id| id.to_string());
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::WorkerRequest,
            payload: serde_json::json!({
                "request_type": "chat",
                "text": said,
                "intent_id": request,
                "messages": [{"role": "user", "content": note}],
                "max_tokens": tell_tokens(fact),
                "temperature": if tools { 0.3 } else { 0.6 },
                "working_memory": working_memory,
                "actions": if tools { action_menu(self.question_open()) } else { Vec::new() },
                "apps": self.apps.iter().map(|a| a.name.clone()).collect::<Vec<_>>(),
                "targets": self.targets().await,
            }),
        });
    }

    /// What an app argument may be: installed apps and open windows.
    async fn targets(&self) -> Vec<String> {
        let wm = self.working.read().await;
        let mut names: Vec<String> = self.apps.iter().map(|a| a.name.clone()).collect();
        // And what each can do by itself: "Surfy: New Private Window".
        names.extend(self.apps.iter().flat_map(|a| a.actions.iter().map(move |(action, _)| format!("{}: {}", a.name, action))));
        names.extend(wm.open_windows.iter().map(|w| with_app_name(w, &self.apps).app_name));
        names.sort();
        names.dedup();
        names
    }

    /// What was said while a question was open wasn't its answer.
    fn settled(&self) {
        self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).settled();
    }

    /// Talking with the user now: MAVIS speaking, a question open, or
    /// something said to it within the last minute.
    fn in_conversation(&self) -> bool {
        let speaking = self.speaking.as_ref().is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst));
        let lately = self.heard_at.lock().unwrap_or_else(|p| p.into_inner()).is_some_and(|at| at.elapsed() < CONVERSATION_FOR);
        speaking || lately || self.question_open()
    }

    /// Whether the permission gate is waiting for an answer.
    fn question_open(&self) -> bool {
        self.awaiting.lock().unwrap_or_else(|p| p.into_inner()).is_open()
    }

    /// "Stop" said on its own: every request still being worked on is
    /// dropped (the worker stops on it too), a question waiting for a yes
    /// is let go, and MAVIS goes quiet.
    fn stop_everything(&self, this: uuid::Uuid) {
        let open: Vec<uuid::Uuid> = self.open_requests.lock().unwrap_or_else(|p| p.into_inner()).drain(..).collect();
        for id in open.into_iter().filter(|id| *id != this) {
            self.no_further(Some(id));
        }
        *self.unanswered.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *self.after_window.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.summarising.lock().unwrap_or_else(|p| p.into_inner()).take();
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::WorkerRequest,
            payload: serde_json::json!({ "request_type": "cancel" }),
        });
        if self.question_open() {
            self.bus.publish(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "planner".to_string(),
                event_type: EventType::Confirmation,
                payload: serde_json::json!({ "approved": false, "quiet": true }),
            });
        }
        self.stop();
    }

    /// Go quiet: drop MAVIS's speech, or with MAVIS silent, pause media.
    fn stop(&self) {
        // The request before this "stop" goes no further: no next step of
        // a task, no late reply.
        self.drop_steps();
        self.task.store(false, std::sync::atomic::Ordering::SeqCst);
        let earlier = *self.before.lock().unwrap_or_else(|p| p.into_inner());
        self.no_further(earlier);
        // Nothing more is coming, so no "one moment" either.
        *self.acknowledge.waiting.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let speaking = self.speaking.as_ref().is_some_and(|s| s.load(std::sync::atomic::Ordering::SeqCst));
        let cut_off = self
            .interrupted_at
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some_and(|at| at.elapsed() < STOPPED_FOR);
        if cut_off && !speaking {
            info!("Planner: MAVIS was already cut off — nothing more to stop");
            return;
        }
        if !speaking {
            info!("Planner: nothing of MAVIS's to stop — pausing media");
            // Quiet: with nothing playing either, "stop" needs no answer.
            self.bus.publish(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "planner".to_string(),
                event_type: EventType::PlanReady,
                payload: serde_json::json!({ "plan": [{"type": "system", "op": "media_pause", "quiet": true}] }),
            });
        }
        for (event_type, payload) in [
            (EventType::TtsInterrupt, serde_json::json!({ "reason": "user_asked" })),
            (EventType::UiStateChange, serde_json::json!({ "state": "idle" })),
        ] {
            self.bus.publish(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "planner".to_string(),
                event_type,
                payload,
            });
        }
    }

    /// Answer again with memory of the last `days` days in front of the
    /// model, as a plain reply.
    async fn answer_from_memory(&self, said: &str, days: u64) {
        let working_memory = self.build_working_memory(said, uuid::Uuid::new_v4(), Some(days)).await;
        let request = self.current.lock().unwrap_or_else(|p| p.into_inner()).map(|id| id.to_string());
        self.bus.publish(Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "planner".to_string(),
            event_type: EventType::WorkerRequest,
            payload: serde_json::json!({
                "request_type": "chat",
                "text": said,
                "intent_id": request,
                "messages": [{"role": "user", "content": said}],
                "max_tokens": 128,
                "temperature": 0.7,
                "working_memory": working_memory,
            }),
        });
    }

    /// Pending system changes to say before the reply, if any. Failures
    /// return None, so a broken store never blocks the actual reply.
    async fn sentinel_lead(&self) -> Option<speech::Spoken> {
        let store = self.sentinel.clone()?;
        let told = tokio::task::spawn_blocking(move || {
            let store = store.lock().unwrap_or_else(|p| p.into_inner());
            speech::lead(&store)
        })
        .await;
        match told {
            Ok(Ok(Some(spoken))) => {
                if spoken.about.is_some() {
                    *self.last_told.lock().unwrap_or_else(|p| p.into_inner()) = spoken.about;
                }
                Some(spoken)
            }
            Ok(Ok(None)) => None,
            Ok(Err(e)) => {
                warn!("Planner: Sentinel store unavailable this turn: {}", e);
                None
            }
            Err(e) => {
                warn!("Planner: Sentinel lookup did not finish: {}", e);
                None
            }
        }
    }

    /// The Sentinel's answer: changes over `days`, or with None the update
    /// last mentioned. None when the Sentinel is off.
    async fn sentinel_answer(&self, days: Option<u64>) -> Option<String> {
        let store = self.sentinel.clone()?;
        let last_told = *self.last_told.lock().unwrap_or_else(|p| p.into_inner());
        let answer = tokio::task::spawn_blocking(move || {
            let store = store.lock().unwrap_or_else(|p| p.into_inner());
            match days {
                Some(d) => speech::answer_changes(&store, d, chrono::Utc::now()),
                None => speech::answer_update(&store, last_told),
            }
        })
        .await;
        match answer {
            Ok(Ok(spoken)) => {
                if spoken.about.is_some() {
                    *self.last_told.lock().unwrap_or_else(|p| p.into_inner()) = spoken.about;
                }
                Some(spoken.text)
            }
            Ok(Err(e)) => Some(format!("You couldn't read the system's history: {}", e)),
            Err(e) => Some(format!("You couldn't read the system's history: {}", e)),
        }
    }

    async fn build_working_memory(
        &self,
        current_intent: &str,
        current_id: uuid::Uuid,
        look_back: Option<u64>,
    ) -> Vec<serde_json::Value> {
        let snapshot = self.working.read().await;
        let mut items = Vec::new();

        // A question MAVIS asked is still open: what's said next may answer it.
        let (question, lapsed) = {
            let awaiting = self.awaiting.lock().unwrap_or_else(|p| p.into_inner());
            (awaiting.question(), awaiting.lapsed())
        };
        if let Some(question) = question {
            items.push(serde_json::json!({
                "source": "waiting",
                "content": format!("You just asked the user {}. Their answer decides it.", question),
            }));
        } else if let Some(question) = lapsed {
            // A late "yes" is told so, not taken for something else.
            items.push(serde_json::json!({
                "source": "waiting",
                "content": format!(
                    "You asked the user {}, but no answer came in time, so nothing ran. If they answer it now, tell them it timed out and they can ask again.",
                    question
                ),
            }));
        }

        // The user profile first, so it appears at the top of context.
        if let Some(name) = &snapshot.user_name {
            items.push(serde_json::json!({
                "source": "user_profile",
                "content": format!("The user's name is {}.", name),
            }));
        }

        // What the last conversation was about, while this one is young:
        // picked up when it fits, not carried on.
        if let Some(last) = &snapshot.last_time {
            let said_now = snapshot.events.iter().filter(|e| e.event_type == EventType::UserIntent).count();
            if said_now <= LAST_TIME_TURNS {
                items.push(serde_json::json!({
                    "source": "last_time",
                    "content": format!(
                        "Last time you talked ({}): {}. Mention it only when it fits, such as when they greet you or it bears on what they ask; never every reply.",
                        when_it_was(last.at, chrono::Utc::now()),
                        last.about.trim_end_matches('.')
                    ),
                }));
            }
        }

        // Semantic-ish recall: pull past exchanges relevant to what was just
        // said. Returns nothing when there's no genuine match, so ordinary
        // chatter doesn't drag irrelevant history into the prompt.
        {
            let store = self.recall.lock().await;

            // A question about a time period ("what was I doing yesterday")
            // wants that whole window, not keyword matches scattered across
            // months — so replay takes precedence when a time reference is
            // present.
            if let Some((start, end, label)) = look_back.map(days_window) {
                // Daily summaries first — they survive decay, so for older
                // periods they may be all that's left.
                {
                    let lt = self.long_term.lock().await;
                    let from = start.format("%Y-%m-%d").to_string();
                    let to = end.format("%Y-%m-%d").to_string();
                    if let Ok(summaries) = lt.summaries_between(&from, &to) {
                        for s in summaries {
                            items.push(serde_json::json!({
                                "source": "daily_summary",
                                "content": format!("On {}: {}", s.date, s.summary),
                            }));
                        }
                    }
                }

                // Stored in UTC, and compared as text: the window must be too.
                let utc = |t: chrono::DateTime<chrono::Local>| t.with_timezone(&chrono::Utc).to_rfc3339();
                match store.recall_between(&utc(start), &utc(end), 12) {
                    Ok(memories) if !memories.is_empty() => {
                        let lines: Vec<String> = memories
                            .iter()
                            .map(|m| format!("{}: {}", m.role, m.text))
                            .collect();
                        items.push(serde_json::json!({
                            "source": "replay",
                            "content": format!("What happened {}: {}", label, lines.join(" | ")),
                        }));
                    }
                    Ok(_) => {
                        items.push(serde_json::json!({
                            "source": "replay",
                            "content": format!("Nothing was recorded {}.", label),
                        }));
                    }
                    Err(e) => warn!("Planner: replay failed: {}", e),
                }
            } else {
                // Only facts the user asked MAVIS to keep. Old sentences and
                // day summaries matched by a shared word are noise the model
                // builds wrong answers from; the past is looked up on request.
                match store.recall(current_intent, 3) {
                    Ok(memories) => {
                        for m in memories.into_iter().filter(|m| m.importance >= crate::memory::recall::FACT_IMPORTANCE) {
                            items.push(serde_json::json!({
                                "source": "recalled",
                                "content": format!("The user told you: {}", m.text),
                            }));
                        }
                    }
                    Err(e) => warn!("Planner: recall failed: {}", e),
                }
            }
        }

        // Date/time is always injected — it's not private, and without it
        // the model guesses at anything time-related.
        items.push(serde_json::json!({
            "source": "datetime",
            "content": match time_zone() {
                Some(zone) => format!(
                    "The current date and time is {} (time zone {}).",
                    chrono::Local::now().format("%A, %-d %B %Y at %-I:%M %p"),
                    zone
                ),
                None => format!("The current date and time is {}.", chrono::Local::now().format("%A, %-d %B %Y at %-I:%M %p")),
            },
        }));

        // What this computer is, so commands that look things up fit it.
        if let Some(profile) = system_profile() {
            // "machine": what it is, not how it is now; said apart from the
            // battery and the rest, which crowded them out of the note
            // read next to the question.
            items.push(serde_json::json!({ "source": "machine", "content": profile }));
        }
        // Battery, sound, screen, Wi-Fi and Bluetooth now: questions about
        // them are answered from this instead of a command.
        let (state, usage) = tokio::join!(crate::system::state::read(), crate::system::usage::latest());
        if let Some(state) = crate::system::state::describe(&state) {
            items.push(serde_json::json!({ "source": "system", "content": state }));
        }
        // How busy and hot it is, measured while they spoke: in the facts,
        // so it's never an action that pulls in unrelated questions.
        items.push(serde_json::json!({ "source": "system", "content": crate::system::usage::describe(&usage) }));

        // The windows on screen, when switched on ([context] active_window).
        if context_source_enabled("MAVIS_CONTEXT_ACTIVE_WINDOW") {
            // App names, not window ids: "Moovie", not "org.kde.moovie".
            let active = snapshot.active_window.as_ref().map(|w| with_app_name(w, &self.apps));
            let open_windows: Vec<WindowInfo> =
                snapshot.open_windows.iter().map(|w| with_app_name(w, &self.apps)).collect();
            match &active {
                Some(window) => items.push(serde_json::json!({
                    "source": "active_window",
                    "content": describe_active_window(window),
                })),
                // Better to say so than let the model pick one from the list.
                None if !snapshot.open_windows.is_empty() => items.push(serde_json::json!({
                    "source": "active_window",
                    "content": "Which window is focused isn't known right now.",
                })),
                None => {}
            }

            if let Some(content) = describe_open_windows(&open_windows, snapshot.active_workspace) {
                items.push(serde_json::json!({ "source": "open_windows", "content": content }));
            }
            // The desktop names itself; nothing here assumes which one.
            if let Ok(desktop) = std::env::var("XDG_CURRENT_DESKTOP") {
                if !desktop.trim().is_empty() {
                    items.push(serde_json::json!({
                        "source": "desktop",
                        "content": format!("The user's desktop (window manager) is {}.", desktop.trim()),
                    }));
                }
            }

            if let Some(project) = &snapshot.project {
                let content = match &project.git_branch {
                    Some(branch) => format!(
                        "The user is working in the {} project (git branch {}) at {}.",
                        project.name, branch, project.path
                    ),
                    None => format!(
                        "The user is working in the {} project at {}.",
                        project.name, project.path
                    ),
                };
                items.push(serde_json::json!({
                    "source": "project",
                    "content": content,
                }));
            }
        }

        // Entity graph — what the user habitually works on, in a line or
        // two for what they say. Chosen by matching phrases before; the
        // model tells whether it's asked about.
        {
            if !current_intent.trim().is_empty() {
                let store = self.entities.lock().await;
                if let Ok(projects) = store.top(EntityKind::Project, 3) {
                    if !projects.is_empty() {
                        let names: Vec<String> =
                            projects.iter().map(|p| p.name.clone()).collect();
                        items.push(serde_json::json!({
                            "source": "known_projects",
                            "content": format!(
                                "Projects the user works in, most frequent first: {}.",
                                names.join(", ")
                            ),
                        }));
                    }
                }
                // What tends to be open alongside the current project.
                if let Some(project) = &snapshot.project {
                    if let Ok(related) = store.related(&project.name, EntityKind::Project, 3) {
                        if !related.is_empty() {
                            let names: Vec<String> = related
                                .iter()
                                .map(|e| format!("{} ({})", e.name, e.kind))
                                .collect();
                            items.push(serde_json::json!({
                                "source": "related_entities",
                                "content": format!(
                                    "Usually alongside {}: {}.",
                                    project.name,
                                    names.join(", ")
                                ),
                            }));
                        }
                    }
                }
            }
        }

        if context_source_enabled("MAVIS_CONTEXT_CALENDAR") {
            if let Some(event) = &snapshot.next_event {
                let content = if event.all_day {
                    format!("The user's next calendar event is \"{}\" (all day).", event.summary)
                } else if event.minutes_until < 60 {
                    format!(
                        "The user's next calendar event is \"{}\", in {} minutes.",
                        event.summary, event.minutes_until
                    )
                } else {
                    format!(
                        "The user's next calendar event is \"{}\", in about {} hours.",
                        event.summary,
                        event.minutes_until / 60
                    )
                };
                items.push(serde_json::json!({
                    "source": "calendar",
                    "content": content,
                }));
            }
        }

        // Conversation so far: everything still in the event ring. The
        // worker keeps as much of it as fits the model's context, newest
        // first; what came before is in the summary.
        //
        // What MAVIS said comes from PlanReady only: WorkerResponse carries
        // the same text, and both would put every reply in twice.
        //
        // The current utterance is skipped: it's the user message itself,
        // and depending on which task ran first it could also already be in
        // the ring.
        // The conversation, oldest first: (who, as the model wrote it, as said).
        let mut turns: Vec<(&str, String, String)> = Vec::new();
        for event in snapshot.recent_events(snapshot.events.len()) {
            // Asides ("On it.") aren't part of the conversation.
            if event.id == current_id || event.payload["aside"] == true {
                continue;
            }
            let turn = match event.event_type {
                EventType::UserIntent => {
                    let text = event.payload.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    ("user", text.clone(), text)
                }
                // MAVIS's turns as it wrote them: tool calls stay tool calls,
                // so the model sees what it did apart from what it said.
                EventType::PlanReady => (
                    "mavis",
                    mavis_turn(&event.payload),
                    event.payload.get("plan").map(plan_says).unwrap_or_default(),
                ),
                // What a command printed, after the call that ran it: without
                // it the model forgets what it found, and repeats a command
                // that failed.
                EventType::ActionComplete if event.payload["action_type"] == "shell" => {
                    let p = &event.payload;
                    let printed = match p["success"].as_bool().unwrap_or(true) {
                        true => p["output"].as_str().unwrap_or_default().trim().to_string(),
                        false => format!("failed: {}", p["error"].as_str().unwrap_or_default().trim()),
                    };
                    let printed = if printed.is_empty() { "(printed nothing)".to_string() } else { printed };
                    ("result", crate::util::truncate_bytes(&printed, RESULT_BYTES).to_string(), String::new())
                }
                _ => continue,
            };
            if !turn.1.is_empty() {
                turns.push(turn);
            }
        }

        // Only the last few turns go in as turns: a small model copies the
        // shape of whatever replies it sees. Earlier ones join the summary's
        // waiting lines, as short notes.
        let recent_from = turns.len().saturating_sub(RECENT_TURNS);
        let mut waiting: Vec<String> = snapshot.earlier.iter().cloned().collect();
        for (who, _, said) in &turns[..recent_from] {
            if !said.is_empty() {
                let name = if *who == "user" { "User" } else { "MAVIS" };
                waiting.push(format!("{}: {}", name, crate::util::truncate_bytes(said, 200)));
            }
        }
        if let Some(line) = earlier_in_conversation(&snapshot.summary, &waiting) {
            items.push(serde_json::json!({ "source": "earlier", "content": line }));
        }
        for (who, content, _) in &turns[recent_from..] {
            items.push(serde_json::json!({ "source": who, "content": content }));
        }

        items
    }

    async fn handle_worker_response(&self, event: Event) -> anyhow::Result<()> {
        let payload = &event.payload;
        if let Some(id) = payload["intent_id"].as_str().and_then(|id| uuid::Uuid::parse_str(id).ok()) {
            {
                let mut unanswered = self.unanswered.lock().unwrap_or_else(|p| p.into_inner());
                if *unanswered == Some(id) {
                    *unanswered = None;
                }
            }
            if self.superseded.lock().unwrap_or_else(|p| p.into_inner()).remove(&id) {
                info!("Planner: answer to half a request dropped; the rest is being answered");
                return Ok(());
            }
            if self.stopped.lock().unwrap_or_else(|p| p.into_inner()).contains(&id) {
                info!("Planner: answer to a request they stopped — dropped");
                return Ok(());
            }
        }
        let response_type = payload.get("type").and_then(|v| v.as_str()).unwrap_or("unknown");

        match response_type {
            "response" => {
                let content = payload
                    .get("result")
                    .and_then(|r| r.get("content"))
                    .and_then(|c| c.as_str())
                    .unwrap_or_default()
                    .trim();
                // Nothing came out: nothing is said, rather than a stock line.
                let plan = if content.is_empty() {
                    info!("Planner: the model's reply was empty");
                    // Done, with nothing to say: the orb stops thinking.
                    self.bus.publish(Event {
                        id: uuid::Uuid::new_v4(),
                        timestamp: chrono::Utc::now(),
                        source: "planner".to_string(),
                        event_type: EventType::UiStateChange,
                        payload: serde_json::json!({ "state": "idle" }),
                    });
                    serde_json::json!([])
                } else {
                    serde_json::json!({"type": "say", "text": content})
                };
                let plan_event = Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "planner".to_string(),
                    event_type: EventType::PlanReady,
                    payload: serde_json::json!({ "plan": plan }),
                };
                self.bus.publish(plan_event);
                self.settled();
                self.maybe_summarise().await;
            }
            "command" => {
                let text = payload.get("text").and_then(|v| v.as_str()).unwrap_or_default();
                let action = payload.get("command").and_then(|v| v.as_str()).unwrap_or_default();
                let call = payload.get("call").and_then(|v| v.as_str()).unwrap_or(action);
                info!("Planner: model chose \"{}\" for \"{}\"", action.replace('\n', " → "), text);
                // The quick model picks small jobs' commands itself; for
                // anything bigger, the work model is asked the same.
                let commands: Vec<&str> = action.lines().filter_map(|l| l.trim_start().strip_prefix("run_command ")).collect();
                if payload["quick"].as_bool() == Some(true) && commands.iter().any(|c| !crate::safety::risk::small_job(&with_root(c))) {
                    let asked = self.asked.lock().unwrap_or_else(|p| p.into_inner()).clone();
                    if let Some(mut asked) = asked.filter(|a| a["intent_id"] == payload["intent_id"] || payload["intent_id"].is_null()) {
                        info!("Planner: more than a small job — the work model picks the commands");
                        asked["model"] = "work".into();
                        self.bus.publish(Event {
                            id: uuid::Uuid::new_v4(),
                            timestamp: chrono::Utc::now(),
                            source: "planner".to_string(),
                            event_type: EventType::WorkerRequest,
                            payload: asked,
                        });
                        return Ok(());
                    }
                }
                // One call for each part of the request: the first runs now,
                // the rest in turn as each one before it works.
                // Said while MAVIS was asking, but not the answer: something
                // new, so the task the question was for is over.
                let answer = action.lines().next().is_some_and(|l| matches!(l.trim(), "confirm" | "cancel"));
                if !answer && self.question_open() {
                    if self.in_task() {
                        info!("Planner: something new while asking — the task is over");
                    }
                    self.task.store(false, std::sync::atomic::Ordering::SeqCst);
                    self.told.lock().unwrap_or_else(|p| p.into_inner()).clear();
                    self.failed.store(false, std::sync::atomic::Ordering::SeqCst);
            self.failures.store(0, std::sync::atomic::Ordering::SeqCst);
                    self.agreed.store(false, std::sync::atomic::Ordering::SeqCst);
                    self.tried.lock().unwrap_or_else(|p| p.into_inner()).clear();
                    self.steps.store(0, std::sync::atomic::Ordering::SeqCst);
                    *self.last_said.lock().unwrap_or_else(|p| p.into_inner()) = text.to_string();
                }
                // Commands make it a task, worked through step by step.
                if !commands.is_empty() {
                    if !self.in_task() {
                        self.heavy.store(false, std::sync::atomic::Ordering::SeqCst);
                        self.helped.lock().unwrap_or_else(|p| p.into_inner()).clear();
                    }
                    self.task.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let mut parts = split_calls(action, call).into_iter();
                let (first, first_call) = parts.next().unwrap_or_default();
                {
                    let mut left = self.steps_left.lock().unwrap_or_else(|p| p.into_inner());
                    left.clear();
                    left.extend(parts);
                }
                self.carry_out(&first, text, &first_call).await;
                let action = first.as_str();
                // A yes or no closes the question at the gate; anything else
                // wasn't the answer.
                if !matches!(action.trim(), "confirm" | "cancel") {
                    self.settled();
                }
                self.maybe_summarise().await;
            }
            "summary" => {
                let sent = self.summarising.lock().unwrap_or_else(|p| p.into_inner()).take().unwrap_or(0);
                let text = payload.get("text").and_then(|v| v.as_str()).unwrap_or_default().trim();
                if !text.is_empty() {
                    let mut wm = self.working.write().await;
                    wm.summary = text.to_string();
                    let folded = sent.min(wm.earlier.len());
                    wm.earlier.drain(..folded);
                    info!("Planner: conversation summary updated ({} lines folded in)", folded);
                }
            }
            "web_result" => self.looked_up(payload).await,
            // Dropped by "stop": nothing to say.
            "cancelled" => {}
            "summary_failed" => {
                self.summarising.lock().unwrap_or_else(|p| p.into_inner()).take();
            }
            // A background summary that failed is tried again later, quietly.
            "error" if payload["request_type"] == "summarise" => {
                self.summarising.lock().unwrap_or_else(|p| p.into_inner()).take();
            }
            "error" => {
                let error_msg = payload
                    .get("error")
                    .and_then(|e| e.as_str())
                    .unwrap_or("Unknown worker error");
                // The detail goes to the log; read out, it was jargon.
                warn!("Planner: the worker failed — {}", error_msg);
                *self.acknowledge.waiting.lock().unwrap_or_else(|p| p.into_inner()) = None;
                let plan_event = Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "planner".to_string(),
                    event_type: EventType::PlanReady,
                    payload: serde_json::json!({
                        "plan": {"type": "say", "text": "Sorry, something went wrong on my side, so I couldn't do that."}
                    }),
                };
                self.bus.publish(plan_event);
                self.settled();
            }
            other => {
                info!("Planner: unhandled WorkerResponse type '{}'", other);
            }
        }

        Ok(())
    }
}
// ---------------------------------------------------------------------------
// Playing and searching
// ---------------------------------------------------------------------------
//
// "Play X" and "search for X": which app and which site, decided from what
// each installed app registers for and from config.toml. No app or site
// names live in code.

/// A site from config.toml: where a query goes, and optionally how to pick
/// the top result off its results page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Site {
    pub name: String,
    search_url: String,
    result_marker: Option<String>,
    play_url: Option<String>,
}

impl Site {
    #[cfg(test)]
    pub fn new(name: &str, search_url: &str) -> Self {
        Self { name: name.to_string(), search_url: search_url.to_string(), ..Default::default() }
    }

    fn from_config(text: &str, section: &str) -> Option<Self> {
        let get = |key| crate::listen::read_setting(text, section, key).filter(|v| !v.is_empty());
        Some(Self {
            name: get("site_name").unwrap_or_default(),
            search_url: get("search_url").filter(|u| u.contains("{query}"))?,
            result_marker: get("result_marker"),
            play_url: get("play_url").filter(|u| u.contains("{id}")),
        })
    }

    fn search(&self, query: &str) -> String {
        self.search_url.replace("{query}", &crate::util::urlencode(query))
    }

    /// "sunbeam on tube" → "sunbeam", when the site is called that.
    fn strip_from<'a>(&self, query: &'a str) -> &'a str {
        let squash = |s: &str| s.to_lowercase().replace(' ', "");
        let name = squash(&self.name);
        match query.rfind(" on ") {
            Some(at) if !name.is_empty() && squash(&query[at + 4..]) == name => query[..at].trim(),
            _ => query,
        }
    }

    fn named(&self, spoken: &str) -> bool {
        let squash = |s: &str| s.to_lowercase().replace(' ', "");
        !self.name.is_empty() && squash(spoken) == squash(&self.name)
    }

    /// The top result's link, read off the results page. None without a
    /// marker in config, without network or curl, or with nothing found.
    async fn top_result(&self, search: &str) -> Option<String> {
        let (marker, play_url) = (self.result_marker.as_deref()?, self.play_url.as_deref()?);
        if cfg!(test) {
            return None;
        }
        let fetched = tokio::time::timeout(
            std::time::Duration::from_secs(6),
            tokio::process::Command::new("curl")
                .args(["-sL", "--max-time", "5", "-A", "Mozilla/5.0 (X11; Linux x86_64)"])
                .args(["-H", "Accept-Language: en", search])
                .output(),
        )
        .await;
        let page = match fetched {
            Ok(Ok(out)) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            _ => {
                warn!("Media: couldn't reach {} — opening the search", self.name);
                return None;
            }
        };
        let Some(id) = id_after(&page, marker) else {
            warn!("Media: no result found on the {} page — opening the search", self.name);
            return None;
        };
        Some(play_url.replace("{id}", &id))
    }
}

/// The id right after `marker`: letters, digits, '-' and '_'.
fn id_after(page: &str, marker: &str) -> Option<String> {
    let at = page.find(marker)? + marker.len();
    let id: String = page[at..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    (!id.is_empty()).then_some(id)
}

/// Sites from config, and the app last asked to play something.
#[derive(Debug, Default)]
pub struct Media {
    pub play_site: Option<Site>,
    pub web_site: Option<Site>,
    last_app_file: Option<std::path::PathBuf>,
}

impl Media {
    /// `[media]` and `[web]` in config.toml; the last app is kept in `data_dir`.
    pub fn configured(data_dir: &std::path::Path) -> Self {
        let text = crate::listen::config_text().unwrap_or_default();
        let media = Self {
            play_site: Site::from_config(&text, "media"),
            web_site: Site::from_config(&text, "web"),
            last_app_file: Some(data_dir.join("media_app")),
        };
        if media.play_site.is_none() {
            info!("Media: no [media] search_url in config.toml — \"play\" in a browser is off");
        }
        media
    }

    #[cfg(test)]
    pub fn with_sites(play_site: Option<Site>, web_site: Option<Site>, last_app_file: Option<std::path::PathBuf>) -> Self {
        Self { play_site, web_site, last_app_file }
    }

    fn last_app(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.last_app_file.as_ref()?).ok()?;
        Some(text.trim().to_string()).filter(|s| !s.is_empty())
    }

    fn remember(&self, app: &str) {
        if let Some(path) = &self.last_app_file {
            if let Err(e) = std::fs::write(path, app) {
                warn!("Media: couldn't remember {}: {}", app, e);
            }
        }
    }
}

/// An app that can play or show something, by its own registration.
pub fn can_play(app: &AppEntry) -> bool {
    app.opens_links || plays_files(app) || own_scheme(app).is_some()
}

fn plays_files(app: &AppEntry) -> bool {
    app.opens.iter().any(|m| m.starts_with("audio/") || m.starts_with("video/"))
}

/// A link type of the app's own ("x-scheme-handler/<name>"), not the web's,
/// for an app that registers nothing else. Editors and terminals register
/// their own link types too, beside files; handing them a search ran
/// `<terminal> <name>:search:…`.
fn own_scheme(app: &AppEntry) -> Option<&str> {
    if app.opens.iter().any(|m| !m.starts_with("x-scheme-handler/")) {
        return None;
    }
    app.opens
        .iter()
        .filter_map(|m| m.strip_prefix("x-scheme-handler/"))
        .find(|s| !matches!(*s, "http" | "https" | "ftp" | "file" | "mailto"))
}

/// Replace a planner placeholder ("play" or "search") with real actions.
pub async fn resolve_media(plan: &mut serde_json::Value, apps: &[AppEntry], media: &Media) {
    let Some(actions) = plan.as_array_mut() else { return };
    let Some(at) = actions.iter().position(|a| matches!(a["type"].as_str(), Some("play" | "search"))) else {
        return;
    };
    let step = actions.remove(at);
    let query = step["query"].as_str().unwrap_or_default();
    let find = |name: &str| apps.iter().find(|a| a.name == name);
    let named = step["app"].as_str().and_then(find);

    let concrete = if step["type"] == "search" {
        match &media.web_site {
            Some(site) => in_browser(site.search(query), named),
            None => note("Nothing was searched: no search site is set. It goes under [web] in config.toml."),
        }
    } else {
        let search_only = step["search_only"].as_bool() == Some(true);
        // "search tunely for X": a site or an app, whichever it names.
        let on = step["on"].as_str();
        let on_app = on.and_then(|o| find_app(o, apps)).filter(|a| can_play(a));
        let stripped = media.play_site.as_ref().map_or(query, |s| s.strip_from(query));
        // The site named ("on tube", "search tube for"): a browser.
        let site_named = stripped != query || on.is_some();
        let (target, used_last) = match (named.or(on_app), on) {
            (Some(app), _) => (Some(app), false),
            // "search the web for X", "search google for X": not the play
            // site and not an app, so a web search.
            (None, Some(o)) if !media.play_site.as_ref().is_some_and(|s| s.named(o)) => {
                let found = match &media.web_site {
                    Some(site) => in_browser(site.search(query), None),
                    None => note(&format!("Nothing was searched: you don't know how to search {}.", o)),
                };
                return splice(actions, at, found);
            }
            _ => {
                let last = media
                    .last_app()
                    .and_then(|n| find(&n))
                    .filter(|a| !site_named || a.opens_links);
                (last, last.is_some())
            }
        };
        let query = stripped;
        let (actions_out, worked) = play_in(query, target, search_only, media).await;
        if worked && !used_last {
            if let Some(app) = target {
                media.remember(&app.name);
            }
        }
        actions_out
    };
    splice(actions, at, concrete);
}

fn splice(actions: &mut Vec<serde_json::Value>, at: usize, with: Vec<serde_json::Value>) {
    for (i, a) in with.into_iter().enumerate() {
        actions.insert(at + i, a);
    }
}

/// Something that didn't go as asked, for MAVIS to tell.
fn note(text: &str) -> Vec<serde_json::Value> {
    vec![serde_json::json!({"type": "note", "text": text})]
}

/// Launch `app`, with a link or a file after its own arguments.
fn launch_with(app: &AppEntry, arg: Option<String>) -> serde_json::Value {
    // Flatpak's @@ markers bracket file arguments; ours goes after.
    let mut parts = crate::util::split_command_line(&app.exec).into_iter().filter(|p| !p.starts_with("@@"));
    let bin = parts.next().unwrap_or_default();
    let args: Vec<String> = parts.chain(arg).collect();
    serde_json::json!({"type": "app", "target": bin, "args": args})
}

fn in_browser(url: String, app: Option<&AppEntry>) -> Vec<serde_json::Value> {
    match app {
        Some(app) => vec![launch_with(app, Some(url))],
        None => vec![serde_json::json!({"type": "app", "target": url})],
    }
}

/// The actions for playing `query` in `app` (None: the default browser),
/// and whether it found something to play.
async fn play_in(query: &str, app: Option<&AppEntry>, search_only: bool, media: &Media) -> (Vec<serde_json::Value>, bool) {
    // A browser, or no app at all: the configured site.
    if app.is_none_or(|a| a.opens_links) {
        let Some(site) = &media.play_site else {
            return (note("Nothing was played: no site is set for playing. It goes under [media] in config.toml."), false);
        };
        let search = site.search(query);
        if !search_only {
            if let Some(link) = site.top_result(&search).await {
                info!("Media: playing {}", link);
                return (in_browser(link, app), true);
            }
            let mut opened = in_browser(search, app);
            opened.extend(note(&format!("Nothing could be played straight away, so {}'s search for {} was opened instead.", site.name, query)));
            return (opened, true);
        }
        return (in_browser(search, app), true);
    }
    let app = app.expect("checked above");

    // A media player: a matching file from the user's music or videos.
    if plays_files(app) && !search_only {
        if let Some(file) = find_media_file(query, &media_dirs()) {
            let title = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            info!("Media: playing {} in {}", title, app.name);
            return (vec![launch_with(app, Some(file.to_string_lossy().into_owned()))], true);
        }
    }

    // An app with its own link type: hand it a search.
    if let Some(scheme) = own_scheme(app) {
        let uri = format!("{}:search:{}", scheme, crate::util::urlencode(query).replace('+', "%20"));
        return (vec![launch_with(app, Some(uri))], true);
    }

    if plays_files(app) {
        return (note(&format!("Nothing was played: {} isn't in their music or videos.", query)), false);
    }
    let mut opened = vec![launch_with(app, None)];
    opened.extend(note(&format!("{} was opened, but you can't search inside it, so nothing is playing.", app.name)));
    (opened, false)
}

/// The user's Music and Videos folders, from user-dirs.dirs, else ~/Music
/// and ~/Videos.
fn media_dirs() -> Vec<std::path::PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return Vec::new() };
    let config = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let from_file = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?.trim().trim_matches('"');
            Some(std::path::PathBuf::from(v.replace("$HOME", &home.to_string_lossy())))
        })
    };
    vec![
        from_file("XDG_MUSIC_DIR").unwrap_or_else(|| home.join("Music")),
        from_file("XDG_VIDEOS_DIR").unwrap_or_else(|| home.join("Videos")),
    ]
}

/// The first media file whose name has every word of the query, apart from
/// small words: "sunbeam by the band" finds "The Band - Sunbeam.mp3".
fn find_media_file(query: &str, dirs: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    const SMALL: &[&str] = &["by", "the", "a", "an", "of", "song", "music", "video", "from"];
    const MEDIA: &[&str] = &[
        "mp3", "flac", "ogg", "opus", "m4a", "aac", "wav", "wma", "mp4", "mkv", "webm", "avi", "mov", "m4v",
    ];
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    };
    let wanted: Vec<String> = words(query).into_iter().filter(|w| !SMALL.contains(&w.as_str())).collect();
    if wanted.is_empty() {
        return None;
    }
    let mut stack: Vec<(std::path::PathBuf, u8)> = dirs.iter().map(|d| (d.clone(), 0)).collect();
    let mut seen = 0;
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    'walk: while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            seen += 1;
            if seen > 20_000 {
                break 'walk;
            }
            let path = entry.path();
            if path.is_dir() {
                if depth < 5 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if !MEDIA.contains(&ext.as_str()) {
                continue;
            }
            let have = words(&path.file_stem().unwrap_or_default().to_string_lossy());
            if wanted.iter().all(|w| have.contains(w)) {
                found.push(path);
            }
        }
    }
    found.sort();
    found.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------
    // strip_address — regression tests for the UTF-8 panic
    // ---------------------------------------------------------------

    /// Each of these panicked before the `get(..)` fix. Whisper emits
    /// non-ASCII often enough that this was reachable from ordinary use.
    #[test]
    fn strip_address_survives_non_ascii() {
        let inputs = [
            "ééé mavis open webby",
            "日本語",
            "é",
            "ée",
            "\u{2019}\u{2019}\u{2019} mavis",
            "café mavis",
            "naïve mavis",
            "—— mavis hello",
            "🙂 mavis",
            "🙂",
        ];
        for input in inputs {
            // The assertion is simply that this returns at all.
            let _ = strip_address(input);
        }
    }

    #[test]
    fn strip_address_never_panics_on_any_prefix_of_multibyte_text() {
        let s = "🙂é日本語 mavis open webby";
        for end in 0..=s.len() {
            if let Some(slice) = s.get(..end) {
                let _ = strip_address(slice);
            }
        }
    }

    #[test]
    fn strip_address_still_strips_the_wake_word() {
        assert_eq!(strip_address("mavis, open webby"), "open webby");
        assert_eq!(strip_address("MAVIS open webby"), "open webby");
        assert_eq!(strip_address("hey mavis, volume up"), "volume up");
        assert_eq!(strip_address("ok mavis. volume up"), "volume up");
        assert_eq!(strip_address("okay mavis volume up"), "volume up");
        assert_eq!(strip_address("  mavis   open webby"), "open webby");
    }

    /// Its name anywhere counts, and a mishearing of it at the start; the
    /// word inside another doesn't.
    #[test]
    fn its_name_is_heard_anywhere() {
        assert!(says_name("what's the alpha at, Mavis?"));
        assert!(says_name("mavis, alpha"));
        assert!(says_name("Mavus, alpha beta"));
        // Its name heard as another word, set off as who's spoken to.
        assert!(says_name("Mabos, can you update alpha?"));
        assert!(says_name("Varres, alpha beta"));
        assert!(says_name("what's the alpha, Bavins?"));
        assert_eq!(without_name("what's the alpha, Bavins?"), "what's the alpha?");
        assert!(!says_name("why do you call me Varres?"), "not set off: it's what they mean");
        assert!(!says_name("alpha beta gamma"));
        assert!(!says_name("mavisalpha beta"));
    }

    /// Its name as speech recognition writes it in another language counts
    /// too; other words in those scripts don't.
    #[test]
    fn its_name_is_heard_in_other_scripts() {
        for named in ["मेभिस, बत्ती बन्द गर", "मेविस, alpha", "Мавис, открой alpha", "メイビス、alpha", "梅维斯 alpha", "메이비스 alpha"] {
            assert!(says_name(named), "{}", named);
        }
        assert_eq!(without_name("बत्ती बन्द गर, मेभिस?"), "बत्ती बन्द गर?");
        for not in ["नमस्ते, कस्तो छ?", "Привет, как дела?", "मौसम कस्तो छ?", "बस, alpha", "这个美味是真的"] {
            assert!(!says_name(not), "{}", not);
        }
    }

    /// The name said in passing comes out; the name as a word stays.
    #[test]
    fn its_name_in_passing_is_not_part_of_the_request() {
        assert_eq!(without_name("how many are pending, Mavis? How many can be updated?"), "how many are pending? How many can be updated?");
        // Not set off by a comma, it's what they mean.
        assert_eq!(without_name("can you open Mavis?"), "can you open Mavis?");
        assert_eq!(without_name("open alpha, Mavis."), "open alpha.");
        assert_eq!(without_name("what is the MAVIS project"), "what is the MAVIS project");
    }

    #[test]
    fn strip_address_leaves_unaddressed_text_alone() {
        assert_eq!(strip_address("open webby"), "open webby");
        assert_eq!(strip_address("what time is it"), "what time is it");
        // Short strings must not be mistaken for a prefix.
        assert_eq!(strip_address("mav"), "mav");
        assert_eq!(strip_address(""), "");
    }

    // ---------------------------------------------------------------
    // System intents
    // ---------------------------------------------------------------

    // ---------------------------------------------------------------
    // Meta-instruction deflection
    // ---------------------------------------------------------------

    // ---------------------------------------------------------------
    // Helpers
    // ---------------------------------------------------------------

    #[test]
    fn urlencode_escapes_correctly() {
        use crate::util::urlencode;
        assert_eq!(urlencode("hello world"), "hello+world");
        assert_eq!(urlencode("a&b=c"), "a%26b%3Dc");
        assert_eq!(urlencode("safe-_.~"), "safe-_.~");
    }

    #[test]
    fn urlencode_handles_non_ascii() {
        use crate::util::urlencode;
        // Must encode per-byte and never panic.
        assert_eq!(urlencode("é"), "%C3%A9");
        let _ = urlencode("日本語 🙂");
    }

    #[test]
    fn strip_env_prefix_removes_assignments() {
        assert_eq!(
            strip_env_prefix("MAVIS_CONTEXT_ACTIVE_WINDOW=1 RUST_LOG=info cargo run"),
            "cargo run"
        );
        assert_eq!(strip_env_prefix("cargo run"), "cargo run");
        assert_eq!(strip_env_prefix("  FOO=bar baz"), "baz");
        // Lowercase keys are not env assignments (e.g. a filename).
        assert_eq!(strip_env_prefix("file=name.txt open"), "file=name.txt open");
    }

    #[test]
    fn strip_env_prefix_survives_non_ascii() {
        for s in ["日本語", "FOO=日本語 bar", "é=1 x", ""] {
            let _ = strip_env_prefix(s);
        }
    }

    #[test]
    fn normalize_collapses_punctuation_and_case() {
        assert_eq!(normalize("Code - OSS"), "code oss");
        assert_eq!(normalize("  Webby  "), "webby");
        assert_eq!(normalize(""), "");
    }

    use crate::oversight::change::{Change, ChangeKind};

    /// Planner on temp stores with one pending pulled-in package.
    fn planner_with_pending_change(
        tag: &str,
    ) -> (Planner, tokio::sync::broadcast::Receiver<Event>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "mavis_planner_{}_{}_{}",
            tag,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let sentinel = SentinelStore::new(&dir.join("sentinel.db")).unwrap();
        let when = chrono::DateTime::from_timestamp(chrono::Utc::now().timestamp() - 3600, 0).unwrap();
        sentinel
            .record_all(&[Change::new(
                ChangeKind::PackageInstalled {
                    name: "alphawm".into(),
                    version: "1.0".into(),
                    requested: false,
                },
                "pacman",
                when,
            )])
            .unwrap();

        let bus = Arc::new(EventBus::new());
        let rx = bus.subscribe();
        let planner = Planner::new(
            bus,
            Arc::new(RwLock::new(WorkingMemory::new())),
            vec![AppEntry { name: "Webby".into(), exec: "webby".into(), opens_links: true, ..Default::default() }],
            Arc::new(Mutex::new(RecallStore::new(&dir.join("recall.db")).unwrap())),
            Arc::new(Mutex::new(LongTermMemory::new(&dir.join("long_term.db")).unwrap())),
            Arc::new(Mutex::new(EntityStore::new(&dir.join("entities.db")).unwrap())),
            Some(Arc::new(std::sync::Mutex::new(sentinel))),
        );
        (planner, rx, dir)
    }

    fn utterance(text: &str) -> Event {
        Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "stt".into(),
            event_type: EventType::UserIntent,
            payload: serde_json::json!({ "text": text, "source": "voice" }),
        }
    }

    fn drain(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Event> {
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            out.push(e);
        }
        out
    }

    /// What the model was handed to tell, from a request's last message.
    fn told(request: &Event) -> Vec<String> {
        request.payload["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["content"].as_str())
            .filter_map(|c| c.strip_prefix("[Not from the user. Tell them, in your own words: "))
            .map(|c| c.trim_end_matches(']').to_string())
            .collect()
    }

    /// The facts handed to the model with a request, by source.
    fn facts(request: &Event, source: &str) -> Vec<String> {
        request.payload["working_memory"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|i| i["source"] == source)
                    .filter_map(|i| i["content"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Pending system changes reach the model as news with the request,
    /// for it to tell first. Once.
    #[tokio::test]
    async fn pending_changes_are_said_before_the_reply() {
        let (planner, mut rx, dir) = planner_with_pending_change("lead");
        planner.handle_event(utterance("open webby")).await.unwrap();
        let events = drain(&mut rx);
        assert!(!events.iter().any(|e| e.event_type == EventType::PlanReady), "nothing said in fixed words");
        let asked = events.iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        let news = facts(asked, "news");
        assert!(news.len() == 1 && news[0].contains("alphawm"), "{:?}", news);

        planner.handle_event(utterance("open webby")).await.unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert!(facts(&asked, "news").is_empty(), "told once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn window(app: &str, title: &str, ws: u64, focused: bool) -> WindowInfo {
        WindowInfo {
            app_name: app.into(),
            window_title: title.into(),
            pid: None,
            workspace_id: Some(ws),
            is_focused: focused,
            id: Some(ws * 100 + app.len() as u64),
        }
    }

    /// The model said "four" with five apps listed, and confused
    /// workspaces. The counts are now worked out before it sees them.
    #[test]
    fn open_windows_are_counted_for_the_model() {
        let windows = vec![
            window("term", "cargo run", 1, true),
            window("term", "htop", 1, false),
            window("files", "Home", 1, false),
            window("webby", "News", 2, false),
            window("notes", "todo", 2, false),
        ];
        let line = describe_open_windows(&windows, Some(1)).unwrap();
        assert!(line.starts_with("5 windows are open, from 4 applications:"), "{}", line);
        assert!(line.contains("term (2 windows, workspace 1)"), "{}", line);
        assert!(line.contains("files (workspace 1)"), "{}", line);
        assert!(line.contains("Windows are on 2 workspaces: 1 and 2."), "{}", line);
        assert!(line.contains("The user is on workspace 1."), "{}", line);
    }

    #[test]
    fn the_focused_window_is_described_without_knowing_the_app() {
        let w = window("anything", "MAVIS_X=1 cargo run", 1, true);
        assert_eq!(describe_active_window(&w), "The focused window is anything — \"cargo run\".");
        let w = window("editor", "main.rs - mavis_core", 1, true);
        assert!(describe_active_window(&w).ends_with("Its title names the file main.rs."));
        // Read aloud, "2>&1 | tee ~/log" was symbols.
        let w = window("term", "cargo run 2>&1 | tee ~/mavis-test.log", 1, true);
        assert_eq!(describe_active_window(&w), "The focused window is term — \"cargo run\".");
        let w = window("term", "make && make install", 1, true);
        assert_eq!(describe_active_window(&w), "The focused window is term — \"make\".");
        // A page title's separator is not a redirection.
        let w = window("webby", "News | Site", 1, true);
        assert_eq!(describe_active_window(&w), "The focused window is webby — \"News | Site\".");
    }

    fn kinds(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn desktop_apps() -> Vec<AppEntry> {
        vec![
            AppEntry { name: "termy".into(), exec: "termy".into(), kinds: kinds(&["terminal", "emulator", "system"]), ..Default::default() },
            AppEntry { name: "Filey File Manager".into(), exec: "filey".into(), kinds: kinds(&["file", "manager", "system"]), ..Default::default() },
            AppEntry { name: "Surfy".into(), exec: "surfy".into(), opens_links: true, kinds: kinds(&["web", "browser", "network"]), ..Default::default() },
            AppEntry { name: "Webby".into(), exec: "webby".into(), opens_links: true, kinds: kinds(&["web", "browser", "network"]), ..Default::default() },
        ]
    }

    #[test]
    fn windows_are_named_after_their_apps() {
        let apps = vec![
            AppEntry { name: "Bulk Rename".into(), exec: "filey --bulk-rename".into(), ..Default::default() },
            AppEntry { name: "Filey File Manager".into(), exec: "filey".into(), ..Default::default() },
            AppEntry { name: "Moovie".into(), exec: "moovie".into(), ..Default::default() },
        ];
        assert_eq!(with_app_name(&window("org.kde.moovie", "film", 1, false), &apps).app_name, "Moovie");
        assert_eq!(with_app_name(&window("filey", "Home", 1, false), &apps).app_name, "Filey File Manager");
        assert_eq!(with_app_name(&window("unknownapp", "x", 1, false), &apps).app_name, "unknownapp");
    }

    /// Two entries share one binary; a misheard name tied between them and
    /// opened nothing.
    #[test]
    fn a_misheard_name_prefers_the_app_named_so() {
        let apps = vec![
            AppEntry { name: "Bulk Rename".into(), exec: "filey --bulk-rename".into(), ..Default::default() },
            AppEntry { name: "Filey File Manager".into(), exec: "filey".into(), ..Default::default() },
        ];
        assert_eq!(misheard_app("filly", &apps).unwrap().name, "Filey File Manager");
    }

    #[test]
    fn just_the_name_with_a_question_mark_is_still_just_the_name() {
        assert_eq!(strip_address("Mavis?"), "");
        assert_eq!(strip_address("Mavis? what time is it"), "what time is it");
    }

    #[test]
    fn a_misheard_name_is_still_an_address() {
        assert_eq!(strip_address("MOVIS, what changed recently?"), "what changed recently?");
        assert_eq!(strip_address("Mavus. open notes"), "open notes");
        // Not set off by punctuation, or not close enough: left alone.
        assert_eq!(strip_address("movies tonight"), "movies tonight");
        assert_eq!(strip_address("Magic, show me"), "Magic, show me");
    }

    /// The name as Parakeet wrote it, set off as who's spoken to.
    #[test]
    fn the_name_misheard_by_its_sound_is_still_the_name() {
        assert_eq!(strip_address("Mohabius, why so slow?"), "why so slow?");
        assert_eq!(strip_address("Navis. open notes"), "open notes");
        assert!(says_name("why so slow, Mahabas?"));
        assert!(says_name("alpha, Mabis?"));
        // Real words with its sound stay words.
        assert!(!says_name("Movies? I'm not watching any."));
        assert!(!says_name("I love movies."));
        assert!(!says_name("so, moves?"));
        assert!(!says_name("well, mobs."));
        // Said alone, the name comes out as a phrase.
        assert!(says_name("Maybe it's."));
        assert_eq!(strip_address("Maybe it's"), "");
        assert!(!says_name("Maybe it's raining."));
    }

    #[tokio::test]
    async fn stop_pauses_media_only_when_mavis_is_silent() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (planner, mut rx, dir) = planner_with_pending_change("stop_media");
        let speaking = Arc::new(AtomicBool::new(false));
        let planner = planner.with_speaking(speaking.clone());

        planner.handle_event(model_did("stop", "stop")).await.unwrap();
        assert!(drain(&mut rx).iter().any(|e| e.payload.to_string().contains("media_pause")));

        speaking.store(true, Ordering::SeqCst);
        planner.handle_event(model_did("stop", "MAVIS, stop.")).await.unwrap();
        let events = drain(&mut rx);
        assert!(events.iter().any(|e| e.event_type == EventType::TtsInterrupt));
        assert!(!events.iter().any(|e| e.payload.to_string().contains("media_pause")), "only MAVIS stops");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn closing_an_app_is_asked_about_first() {
        let plan = serde_json::json!([
            {"type": "close", "app": "Surfy Web Browser", "windows": [11, 12]},
            {"type": "say", "text": "Closed Surfy Web Browser."},
        ]);
        let a = crate::safety::risk::assess_plan(&plan);
        assert_eq!(a.verdict, crate::safety::risk::Verdict::Confirm);
        assert_eq!(a.what, "close Surfy Web Browser");
    }

    /// Only the last few turns go in as turns; earlier ones become notes.
    #[tokio::test]
    async fn only_the_latest_turns_go_in_as_turns() {
        let (planner, _rx, dir) = planner_with_pending_change("recent");
        {
            let mut wm = planner.working.write().await;
            for i in 0..10 {
                wm.push_event(utterance(&format!("ask {}", i)));
                wm.push_event(Event {
                    id: uuid::Uuid::new_v4(),
                    timestamp: chrono::Utc::now(),
                    source: "planner".into(),
                    event_type: EventType::PlanReady,
                    payload: serde_json::json!({"plan": {"type": "say", "text": format!("reply {}", i)}}),
                });
            }
        }
        let items = planner.build_working_memory("next", uuid::Uuid::new_v4(), None).await;
        let turns: Vec<&str> = items
            .iter()
            .filter(|i| i["source"] == "user" || i["source"] == "mavis")
            .filter_map(|i| i["content"].as_str())
            .collect();
        assert_eq!(turns.len(), RECENT_TURNS);
        assert_eq!(turns[0], "ask 6");
        let earlier = items.iter().find(|i| i["source"] == "earlier").unwrap()["content"].as_str().unwrap().to_string();
        assert!(earlier.contains("User: ask 0") && earlier.contains("MAVIS: reply 5"), "{}", earlier);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MAVIS's earlier turns reach the model as it wrote them: a tool call
    /// stays a tool call, a reply stays a reply.
    #[test]
    fn earlier_turns_are_as_the_model_wrote_them() {
        let call = "<tool_call>\n{\"name\": \"undo\", \"arguments\": {}}\n</tool_call>";
        let did = serde_json::json!({"plan": [{"type": "undo"}], "did": call});
        assert_eq!(mavis_turn(&did), call);
        let said = serde_json::json!({"plan": {"type": "say", "text": "Hello."}});
        assert_eq!(mavis_turn(&said), "Hello.");
        assert_eq!(mavis_turn(&serde_json::json!({"plan": []})), "");
    }

    /// What happened is told at the end of the plan, once the rest worked;
    /// first when the session is about to end.
    #[test]
    fn the_outcome_is_told_after_the_plan() {
        let plan = with_tell(serde_json::json!([{"type": "system", "op": "volume_up"}]), "volume_up");
        assert_eq!(plan[1], serde_json::json!({"type": "tell", "fact": "You have just done this for them: turn the volume up a step."}));
        let plan = with_tell(serde_json::json!([{"type": "system", "op": "logout"}]), "logout");
        assert_eq!(plan[0]["type"], "tell");
        let plan = with_tell(serde_json::json!([{"type": "app"}, {"type": "note", "text": "Only the search page."}]), "play x");
        assert_eq!(plan[1]["fact"], "Only the search page.", "a note is told instead of done");
        assert_eq!(with_tell(serde_json::json!([{"type": "undo"}]), "undo"), serde_json::json!([{"type": "undo"}]));
    }

    #[test]
    fn what_came_before_is_the_summary_then_the_lines_after_it() {
        let waiting = vec!["User: ccc".to_string(), "MAVIS: ddd".to_string()];
        assert_eq!(
            earlier_in_conversation("aaa bbb.", &waiting).unwrap(),
            "Earlier in this conversation: aaa bbb. Then: User: ccc / MAVIS: ddd"
        );
        assert_eq!(earlier_in_conversation("aaa.", &[]).unwrap(), "Earlier in this conversation: aaa.");
        assert_eq!(earlier_in_conversation("", &[]), None);
    }

    #[tokio::test]
    async fn a_yes_with_no_question_waiting_says_so() {
        let (planner, _rx, dir) = planner_with_pending_change("late-yes");
        let err = planner.action_plan("confirm", "yes go ahead").await.unwrap_err();
        assert!(err.starts_with("Nothing was done"), "{}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_website_named_like_an_installed_app_opens_the_app() {
        let apps = vec![AppEntry { name: "Surfy".into(), exec: "surfy".into(), ..Default::default() }];
        assert_eq!(app_for_website("surfy.com", "Open Surfy.", &apps), Some("Surfy"));
        assert_eq!(app_for_website("www.surfy.com", "open surfy please", &apps), Some("Surfy"));
        assert_eq!(app_for_website("surfy.com", "go to surfy.com", &apps), None, "the website was asked for");
        assert_eq!(app_for_website("news.example", "open the news", &apps), None);
        assert_eq!(app_for_website("Surfy", "open surfy", &apps), None, "not a website");
    }

    #[tokio::test]
    async fn switching_to_the_workspace_youre_on_says_so() {
        let (planner, _rx, dir) = planner_with_pending_change("workspace");
        planner.working.write().await.active_workspace = Some(2);
        assert_eq!(
            planner.action_plan("workspace 2", "switch to workspace two").await.unwrap_err(),
            "Nothing was done: the user is already on workspace 2."
        );
        assert!(planner.action_plan("workspace 1", "switch to workspace one").await.is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Moving an app that isn't open to a workspace opens it there.
    #[tokio::test]
    async fn an_app_not_open_is_opened_on_the_workspace() {
        let (planner, _rx, dir) = planner_with_pending_change("open_on");
        let plan = planner.action_plan("move_to_workspace 2 Webby", "open webby on workspace two").await.unwrap();
        let plan = with_tell(plan, "move_to_workspace 2 Webby");
        assert_eq!(plan[0], serde_json::json!({"type": "workspace", "index": 2}));
        assert_eq!(plan.as_array().unwrap().last().unwrap()["fact"], format!("{}open Webby on workspace 2.", DONE));
        assert!(plan.as_array().unwrap().len() >= 3, "nothing launched: {}", plan);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a command printed stays in the conversation, after its call.
    #[tokio::test]
    async fn a_commands_output_stays_in_the_conversation() {
        let (planner, _rx, dir) = planner_with_pending_change("result");
        {
            let mut wm = planner.working.write().await;
            wm.push_event(utterance("aaa"));
            wm.push_event(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "planner".into(),
                event_type: EventType::PlanReady,
                payload: serde_json::json!({"plan": [{"type": "shell"}], "did": "<call bbb>"}),
            });
            wm.push_event(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "executor".into(),
                event_type: EventType::ActionComplete,
                payload: serde_json::json!({"action_type": "shell", "success": false, "error": "exit 1: ccc"}),
            });
        }
        let items = planner.build_working_memory("ddd", uuid::Uuid::new_v4(), None).await;
        let turns: Vec<(&str, &str)> = items
            .iter()
            .filter(|i| matches!(i["source"].as_str(), Some("user" | "mavis" | "result")))
            .map(|i| (i["source"].as_str().unwrap(), i["content"].as_str().unwrap()))
            .collect();
        assert_eq!(turns, [("user", "aaa"), ("mavis", "<call bbb>"), ("result", "failed: exit 1: ccc")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ring holds 50 events. Turns that leave it are folded into a
    /// summary by the model, so the conversation carries on.
    #[tokio::test]
    async fn turns_that_leave_the_ring_are_summarised_not_dropped() {
        let (planner, mut rx, dir) = planner_with_pending_change("compression");
        {
            let mut wm = planner.working.write().await;
            wm.push_event(utterance("aaa bbb"));
            for i in 0..60 {
                wm.push_event(utterance(&format!("filler {}", i)));
            }
            assert_eq!(wm.events.len(), 50);
            assert_eq!(wm.earlier.front().map(String::as_str), Some("User: aaa bbb"), "kept for the summary");
        }
        drain(&mut rx);
        planner.maybe_summarise().await;
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert_eq!(asked.payload["request_type"], "summarise");
        assert_eq!(asked.payload["lines"][0], "User: aaa bbb");
        planner.maybe_summarise().await;
        assert!(drain(&mut rx).is_empty(), "one summary at a time");

        let summary = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "worker".into(),
            event_type: EventType::WorkerResponse,
            payload: serde_json::json!({"type": "summary", "text": "The user said aaa bbb."}),
        };
        planner.handle_event(summary).await.unwrap();
        assert!(planner.working.read().await.earlier.is_empty(), "folded in");
        let items = planner.build_working_memory("what was I saying?", uuid::Uuid::new_v4(), None).await;
        let earlier = items.iter().find(|i| i["source"] == "earlier").expect("the summary");
        assert!(earlier["content"].as_str().unwrap().contains("The user said aaa bbb."), "{}", earlier);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn model_did(action: &str, said: &str) -> Event {
        Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "worker".into(),
            event_type: EventType::WorkerResponse,
            payload: serde_json::json!({ "type": "command", "command": action, "text": said }),
        }
    }

    fn executor_told(fact: &str) -> Event {
        Event {
            source: "executor".into(),
            event_type: EventType::Tell,
            payload: serde_json::json!({ "fact": fact }),
            ..model_did("", "")
        }
    }

    fn plans(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<serde_json::Value> {
        drain(rx).into_iter().filter(|e| e.event_type == EventType::PlanReady).map(|e| e.payload["plan"].clone()).collect()
    }

    /// A request with several parts runs every part, in order, each after
    /// the one before worked; a launched app's window is waited for; and
    /// only then is everything told, once, without asking for more.
    #[tokio::test]
    async fn every_part_of_a_request_is_done_in_order() {
        let (planner, mut rx, dir) = planner_with_pending_change("parts");
        let said = "open webby on workspace 2 and make it full screen";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("workspace 2\nopen Webby\nfullscreen Webby", said)).await.unwrap();
        let first = plans(&mut rx);
        assert_eq!(first.len(), 1, "one part at a time: {:?}", first);
        assert_eq!(first[0][0]["type"], "workspace");

        planner.handle_event(executor_told(&done("workspace 2"))).await.unwrap();
        let second = plans(&mut rx);
        assert_eq!(second.len(), 1);
        assert!(second[0].to_string().contains("webby"), "{}", second[0]);

        // Launched, but no window yet: full screen waits for it.
        planner.handle_event(executor_told(&done("open Webby"))).await.unwrap();
        assert!(plans(&mut rx).is_empty(), "nothing to make full screen yet");
        let windows = |list: serde_json::Value| Event {
            source: "context_poller".into(),
            event_type: EventType::ContextUpdate,
            payload: serde_json::json!({ "open_windows": list, "captured_at": 0 }),
            ..model_did("", "")
        };
        planner.handle_event(windows(serde_json::json!([]))).await.unwrap();
        assert!(plans(&mut rx).is_empty(), "still waiting");
        let webby = serde_json::json!([{"app_name": "webby", "window_title": "Home", "pid": 7, "id": 41}]);
        planner.handle_event(windows(webby)).await.unwrap();
        let third = plans(&mut rx);
        assert_eq!(third.len(), 1);
        assert_eq!(third[0][0], serde_json::json!({"type": "fullscreen", "window": 41}));

        planner.handle_event(executor_told(&done("fullscreen Webby"))).await.unwrap();
        let out = drain(&mut rx);
        assert!(out.iter().all(|e| e.event_type != EventType::PlanReady));
        let report: Vec<&Event> = out.iter().filter(|e| e.event_type == EventType::WorkerRequest).collect();
        assert_eq!(report.len(), 1, "told once");
        let note = report[0].payload["messages"][0]["content"].as_str().unwrap();
        assert_eq!(note.matches(DONE).count(), 1, "said once: {}", note);
        let all = "workspace (2); then open an installed app (Webby); then make an app's window full screen (Webby)";
        assert!(note.contains(all), "{}", note);
        assert_eq!(report[0].payload["actions"], serde_json::json!([]), "no more/done check: nothing left to pick");
        assert!(report[0].payload.get("follow_up").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A part that fails stops the rest; what ran and what failed are told,
    /// never a part that wasn't reached.
    #[tokio::test]
    async fn a_failed_part_stops_the_rest() {
        let (planner, mut rx, dir) = planner_with_pending_change("part_fails");
        let said = "go to workspace 3 and close webby";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("workspace 3\nclose Webby\nvolume_up", said)).await.unwrap();
        assert_eq!(plans(&mut rx).len(), 1);
        planner.handle_event(executor_told(&done("workspace 3"))).await.unwrap();
        let out = drain(&mut rx);
        assert!(out.iter().all(|e| e.event_type != EventType::PlanReady), "Webby isn't open: nothing runs");
        let note = out.iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap().payload["messages"][0]["content"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(note.contains("workspace (3)") && note.contains("Webby isn't open"), "{}", note);
        assert!(!note.contains("volume"), "a part not reached isn't told: {}", note);
        assert!(planner.steps_left.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A question about the world is looked up online, and what was found
    /// goes back to the model to answer from; a failed look-up says so;
    /// one for an earlier request is dropped.
    #[test]
    fn stop_said_on_its_own_is_heard_without_the_model() {
        for stop in ["Stop.", "Would you stop?", "Mavis, stop it!", "shut up", "Okay, that's enough", "cancel that please"] {
            assert!(is_stop(stop), "{}", stop);
        }
        for not in ["stop the music", "don't stop", "can you stop the timer at five", "stop watch"] {
            assert!(!is_stop(not), "{}", not);
        }
        // In other languages, with the name or without, in any script.
        for stop in ["¡Basta!", "Mavis, ça suffit.", "Hör auf!", "रोक", "मेभिस, चुप लाग।", "बस करो", "Стоп!", "やめて", "够了", "Ruko"] {
            assert!(is_stop(stop), "{}", stop);
        }
        for not in ["para la música", "रोक्नुहोस् गीत", "basta con alpha", "bas alpha"] {
            assert!(!is_stop(not), "{}", not);
        }
    }

    /// "Stop" goes past everything being worked on: the worker is told to
    /// drop it, and what comes back for earlier requests is dropped too.
    #[tokio::test]
    async fn stop_stops_everything_at_once() {
        let (planner, mut rx, dir) = planner_with_pending_change("stop-now");
        let earlier = utterance("tell me about the weather");
        planner.handle_event(earlier.clone()).await.unwrap();
        drain(&mut rx);
        planner.handle_event(utterance("Would you stop?")).await.unwrap();
        let sent = drain(&mut rx);
        assert!(sent.iter().any(|e| e.payload["request_type"] == "cancel"), "the worker drops what it's on");
        assert!(sent.iter().all(|e| e.payload["request_type"] != "chat"), "not sent to the model");
        assert!(sent.iter().any(|e| e.event_type == EventType::TtsInterrupt));

        let late = Event {
            payload: serde_json::json!({
                "type": "response", "result": {"content": "Here's the weather."}, "intent_id": earlier.id.to_string(),
            }),
            ..model_did("", "")
        };
        planner.handle_event(late).await.unwrap();
        assert!(drain(&mut rx).iter().all(|e| e.event_type != EventType::PlanReady), "the earlier reply isn't said");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The mic notice waits for a quiet moment: said mid-conversation, it
    /// talked over the user.
    #[tokio::test]
    async fn the_mic_notice_never_interrupts_a_conversation() {
        let (planner, mut rx, dir) = planner_with_pending_change("mic");
        let notice = Event {
            source: "stt".into(),
            event_type: EventType::Tell,
            payload: serde_json::json!({ "fact": "their microphone level is probably too low", "notice": "mic" }),
            ..utterance("")
        };
        planner.handle_event(notice.clone()).await.unwrap();
        assert!(drain(&mut rx).iter().any(|e| e.event_type == EventType::WorkerRequest), "told when quiet");
        planner.handle_event(utterance("what's the time?")).await.unwrap();
        drain(&mut rx);
        planner.handle_event(notice).await.unwrap();
        assert!(drain(&mut rx).is_empty(), "held back mid-conversation");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_about_this_computer_goes_into_a_search() {
        let private = vec!["home_net_5g".to_string(), "Desk Speaker".to_string()];
        assert_eq!(without_private("wifi status HOME_NET_5G", &private), "wifi status");
        assert_eq!(without_private("pair desk speaker manual", &private), "pair manual");
        assert_eq!(without_private("error in /home/sam/notes.txt", &private), "error in");
        assert_eq!(without_private("weather tomorrow Alpha City", &private), "weather tomorrow Alpha City");
    }

    #[tokio::test]
    async fn the_world_is_looked_up_online() {
        let (planner, mut rx, dir) = planner_with_pending_change("online");
        let asked = utterance("when does the new film come out here?");
        planner.handle_event(asked.clone()).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("look_up_online new film release date", "when does it come out?")).await.unwrap();
        let sent = drain(&mut rx).into_iter().find(|e| e.payload["request_type"] == "web").expect("a web request");
        assert_eq!(sent.payload["query"], "new film release date");
        assert_eq!(sent.payload["intent_id"], asked.id.to_string());

        let found = |intent: uuid::Uuid, text: &str| Event {
            payload: serde_json::json!({
                "type": "web_result", "query": "new film release date", "text": text,
                "error": "the search found nothing", "location": "Where they are: Alpha City.",
                "intent_id": intent.to_string(),
            }),
            ..model_did("", "")
        };
        planner.handle_event(found(asked.id, "1. Film (example.org): out on 1 May.")).await.unwrap();
        let report = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        let note = &told(&report)[0];
        assert!(note.contains("out on 1 May") && note.contains("Alpha City"), "{}", note);
        assert!(report.payload.get("task").is_none(), "told by the quick model, not handed over");
        assert_eq!(report.payload["actions"], serde_json::json!([]), "told in words: nothing to pick");

        planner.handle_event(found(asked.id, "")).await.unwrap();
        let report = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert!(told(&report)[0].contains("couldn't look it up"), "{:?}", told(&report));
        assert_eq!(report.payload["actions"], serde_json::json!([]));

        planner.handle_event(found(uuid::Uuid::new_v4(), "old news")).await.unwrap();
        assert!(drain(&mut rx).iter().all(|e| e.event_type != EventType::WorkerRequest), "an earlier request's");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn command_ran(command: &str, ok: bool, printed: &str) -> Event {
        Event {
            source: "executor".into(),
            event_type: EventType::ActionComplete,
            payload: serde_json::json!({
                "action_type": "shell", "description": command, "success": ok,
                "output": printed, "error": printed,
            }),
            ..model_did("", "")
        }
    }

    /// A program used wrongly has its own help read before the next try,
    /// once a task: the next step sees the failure and the help together.
    #[tokio::test]
    async fn a_misused_program_has_its_help_read() {
        let (planner, mut rx, dir) = planner_with_pending_change("help");
        let said = "list my snapshots";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("run_command alphatool --lst", said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(command_ran("alphatool --lst", false, "alphatool: unrecognized option '--lst'")).await.unwrap();
        let sent = drain(&mut rx);
        let help = sent.iter().find(|e| e.event_type == EventType::PlanReady).expect("the help is read");
        assert_eq!(help.payload["plan"][0]["command"], "alphatool --help");
        assert!(sent.iter().all(|e| e.event_type != EventType::WorkerRequest), "not before the help is read");

        planner.handle_event(command_ran("alphatool --help", true, "--list  show the snapshots")).await.unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).expect("the next step");
        let note = asked.payload["messages"][0]["content"].as_str().unwrap();
        assert!(note.contains("unrecognized option '--lst'") && note.contains("--list  show the snapshots"), "{}", note);

        // Read once a task: a second misuse goes straight to the next step.
        planner.handle_event(model_did("run_command alphatool --lisst", said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(command_ran("alphatool --lisst", false, "alphatool: unrecognized option '--lisst'")).await.unwrap();
        let sent = drain(&mut rx);
        assert!(sent.iter().any(|e| e.event_type == EventType::WorkerRequest));
        assert!(sent.iter().all(|e| e.event_type != EventType::PlanReady));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// After a Timeshift snapshot is made or deleted, its own app opens.
    #[test]
    fn timeshift_opens_its_app_afterwards() {
        use crate::privileged::snapshots::Tool;
        let apps = vec![
            AppEntry { name: "Alpha".into(), exec: "alpha".into(), ..Default::default() },
            AppEntry { name: "Timeshift".into(), exec: "timeshift-launcher".into(), ..Default::default() },
        ];
        let app = snapshot_app(Some(Tool::Timeshift), &apps).unwrap();
        assert_eq!((app["type"].as_str(), app["target"].as_str()), (Some("app"), Some("timeshift-launcher")));
        assert!(matches!(crate::safety::risk::assess(&app).verdict, crate::safety::risk::Verdict::Allow));
        assert_eq!(snapshot_app(Some(Tool::Snapper), &apps), None);
        assert_eq!(snapshot_app(Some(Tool::Timeshift), &apps[..1]), None);
    }

    /// Changes are shown in the terminal that's open, else an installed one.
    #[test]
    fn changes_are_shown_in_a_terminal() {
        let kinds = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let apps = vec![
            AppEntry { name: "Alpha IDE".into(), exec: "alpha-ide".into(), kinds: kinds(&["development", "terminal"]), ..Default::default() },
            AppEntry { name: "Beta Term".into(), exec: "betaterm".into(), kinds: kinds(&["terminal", "emulator"]), ..Default::default() },
            AppEntry { name: "Gamma Term".into(), exec: "gammaterm --single".into(), kinds: kinds(&["terminal", "emulator"]), ..Default::default() },
        ];
        let window = window("gammaterm", "~", 1, false);
        assert_eq!(terminal_for(&apps, &[window]), Some(vec!["gammaterm".to_string(), "--single".to_string()]));
        assert_eq!(terminal_for(&apps[..1], &[]), None, "an editor with a terminal inside isn't one");
    }

    /// Root package and snapshot commands go through the root service's
    /// actions; reading and cleaning commands don't.
    #[test]
    fn root_package_work_goes_through_the_service() {
        let job = |c: &str| package_job(c).unwrap_or_default();
        assert!(job("sudo pacman -Syu").contains("update_system"));
        assert!(job("pacman -S --needed alpha").contains("install_packages"), "with or without sudo");
        assert!(job("sudo pacman -Rns alpha").contains("remove_packages"));
        assert!(job("sudo pacman -U ./alpha.pkg.tar.zst").contains("theirs"));
        assert!(job("sudo apt-get install -y alpha").contains("install_packages"));
        assert!(job("sudo dnf remove alpha").contains("remove_packages"));
        assert!(job("sudo timeshift --list").contains("list_snapshots"));
        assert!(job("yay -S alpha").contains("AUR"));
        assert!(job("paru").contains("AUR"), "bare, it updates");
        assert!(job("makepkg -si").contains("build script"));
        assert!(job("flatpak install flathub org.alpha.App").contains("Flatpak"));
        assert!(job("sudo dpkg -i alpha.deb").contains("package file"));
        for reads in ["sudo pacman -Sc", "pacman -Ss alpha", "pacman -Si alpha", "pacman -Qkk alpha", "yay -Qua", "paru -Ss alpha", "apt list --upgradable", "flatpak list", "timeshift --help", "sudo journalctl -b -p err"] {
            assert_eq!(package_job(reads), None, "{} only reads", reads);
        }
    }

    /// Small jobs (look-ups, logs, updates, installs) stay with the quick
    /// model until two steps fail; anything bigger is the work model's, and
    /// the quick model's pick of it is asked of the work model instead.
    #[tokio::test]
    async fn small_jobs_stay_with_the_quick_model() {
        let (planner, mut rx, dir) = planner_with_pending_change("small");
        let model_for = |rx: &mut tokio::sync::broadcast::Receiver<Event>| {
            let asked = drain(rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).expect("a request to the model");
            asked.payload["model"].as_str().unwrap_or_default().to_string()
        };
        let said = "check the error log";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("run_command journalctl -b -p err", said)).await.unwrap();
        planner.handle_event(command_ran("journalctl -b -p err", false, "exit 2: alpha")).await.unwrap();
        assert_eq!(model_for(&mut rx), "quick", "one failure: still the quick model");
        planner.handle_event(model_did("run_command journalctl -p err", said)).await.unwrap();
        planner.handle_event(command_ran("journalctl -p err", false, "exit 2: beta")).await.unwrap();
        assert_eq!(model_for(&mut rx), "work", "two failures: the work model takes over");

        // The quick model picked a project command: asked of the work model.
        let said = "build the alpha project";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        let mut quick = model_did("run_command cargo build --release", said);
        quick.payload["quick"] = true.into();
        planner.handle_event(quick).await.unwrap();
        let sent = drain(&mut rx);
        assert!(sent.iter().all(|e| e.event_type != EventType::PlanReady), "not run as the quick model picked it");
        let again = sent.iter().find(|e| e.event_type == EventType::WorkerRequest).expect("asked again");
        assert_eq!((again.payload["model"].as_str(), again.payload["text"].as_str()), (Some("work"), Some(said)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A request that needs commands is a task: after each step, failed or
    /// not, the work model sees everything so far and picks the next step;
    /// the same check may run again; a closed password box ends it.
    #[tokio::test]
    async fn a_task_goes_on_step_by_step() {
        let (planner, mut rx, dir) = planner_with_pending_change("task");
        let said = "install alphawm and open it";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        let next = |rx: &mut tokio::sync::broadcast::Receiver<Event>| {
            drain(rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).expect("a request to the model")
        };

        planner.handle_event(model_did("run_command pacman -Si alphawm", said)).await.unwrap();
        assert_eq!(plans(&mut rx).len(), 1);
        planner.handle_event(command_ran("pacman -Si alphawm", true, "Name : alphawm")).await.unwrap();
        let asked = next(&mut rx);
        assert_eq!(asked.payload["task"], true, "the model picks the next step");
        let note = asked.payload["messages"][0]["content"].as_str().unwrap();
        assert!(note.contains(said) && note.contains("Name : alphawm") && note.contains("next step"), "{}", note);
        assert!(!asked.payload["actions"].as_array().unwrap().is_empty());

        // The same check again is allowed in a task.
        planner.handle_event(model_did("run_command pacman -Si alphawm", said)).await.unwrap();
        assert_eq!(plans(&mut rx).len(), 1, "run again");
        // A step that failed goes back too, to try another way.
        planner.handle_event(command_ran("pacman -Si alphawm", false, "exit 1: error: target not found")).await.unwrap();
        let note = next(&mut rx).payload["messages"][0]["content"].as_str().unwrap().to_string();
        assert!(note.contains("target not found") && note.contains("Name : alphawm"), "all of it so far: {}", note);

        // After a failed step it never goes on to root by itself.
        planner.handle_event(model_did("run_command sudo pacman -S alphawm", said)).await.unwrap();
        let after = drain(&mut rx);
        assert!(!after.iter().any(|e| e.event_type == EventType::PlanReady), "nothing runs");
        let note = after.iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap().payload["messages"][0]["content"].to_string();
        assert!(note.contains("never try again as root"), "{}", note);

        // Asked for by them, it runs; a root command that failed (a
        // closed password box) then ends the task.
        let said = "restart alphad with sudo";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("run_command pkexec systemctl restart alphad", said)).await.unwrap();
        assert_eq!(plans(&mut rx).len(), 1, "theirs to ask for");
        planner.handle_event(command_ran("pkexec systemctl restart alphad", false, "exit 126: dismissed")).await.unwrap();
        let asked = next(&mut rx);
        assert!(asked.payload.get("task").is_none(), "told, not carried on");
        assert_eq!(asked.payload["actions"], serde_json::json!([]));
        assert!(!planner.in_task());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A risky question is said in the gate's words, never the model's,
    /// and what would run is shown as well.
    #[tokio::test]
    async fn a_risky_question_is_said_word_for_word() {
        let (planner, mut rx, dir) = planner_with_pending_change("exact");
        let question = Event {
            source: "permission_gate".into(),
            event_type: EventType::Tell,
            payload: serde_json::json!({ "fact": "Ask the user…", "say": "Shall I run this: mv a b? It modifies or deletes data.", "show": "mv a b" }),
            ..model_did("", "")
        };
        planner.handle_event(question).await.unwrap();
        let out = drain(&mut rx);
        assert!(!out.iter().any(|e| e.event_type == EventType::WorkerRequest), "not put to the model");
        let plan = out.iter().find(|e| e.event_type == EventType::PlanReady).unwrap().payload["plan"].clone();
        assert_eq!(plan[0]["type"], "notify");
        assert_eq!(plan[0]["message"], "mv a b");
        assert_eq!(plan[1]["text"], "Shall I run this: mv a b? It modifies or deletes data.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Partway through a job, a change waits for the plan to be agreed;
    /// looking things up doesn't. A new request starts over.
    #[tokio::test]
    async fn a_job_says_its_plan_before_changing_anything() {
        let (planner, mut rx, dir) = planner_with_pending_change("plan_first");
        let said = "replace my old snapshot";
        planner.handle_event(utterance(said)).await.unwrap();
        planner.handle_event(model_did("run_command ls ~/notes", said)).await.unwrap();
        planner.handle_event(command_ran("ls ~/notes", true, "alpha.txt")).await.unwrap();
        drain(&mut rx);

        planner.handle_event(model_did("run_command mv ~/notes/alpha.txt ~/notes/beta.txt", said)).await.unwrap();
        let after = drain(&mut rx);
        assert!(!after.iter().any(|e| e.event_type == EventType::PlanReady), "nothing changes yet");
        let note = after.iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap().payload["messages"][0]["content"].to_string();
        assert!(note.contains("call plan"), "{}", note);

        planner.handle_event(model_did("run_command cat ~/notes/alpha.txt", said)).await.unwrap();
        assert_eq!(plans(&mut rx).len(), 1, "reading still runs");

        let agreed = Event {
            source: "executor".into(),
            event_type: EventType::Tell,
            payload: serde_json::json!({ "fact": format!("{}rename alpha.txt to beta.txt", AGREED) }),
            ..model_did("", "")
        };
        planner.handle_event(agreed).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("run_command mv ~/notes/alpha.txt ~/notes/beta.txt", said)).await.unwrap();
        assert_eq!(plans(&mut rx).len(), 1, "agreed: it goes on to the gate");

        planner.handle_event(utterance("something else")).await.unwrap();
        assert!(!planner.agreed.load(std::sync::atomic::Ordering::SeqCst), "a new request starts over");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A task stops after its last allowed step and says what's left.
    #[tokio::test]
    async fn a_task_stops_at_its_limit() {
        let (planner, mut rx, dir) = planner_with_pending_change("task_limit");
        planner.handle_event(utterance("tidy my downloads")).await.unwrap();
        planner.handle_event(model_did("run_command ls ~/Downloads", "tidy my downloads")).await.unwrap();
        drain(&mut rx);
        planner.steps.store(TASK_STEPS - 1, std::sync::atomic::Ordering::SeqCst);
        planner.handle_event(command_ran("ls ~/Downloads", true, "a.pdf")).await.unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert!(told(&asked)[0].contains("still left"), "{:?}", told(&asked));
        assert!(asked.payload.get("task").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The answer to MAVIS's question carries the task on, with what it
    /// has done so far.
    #[tokio::test]
    async fn a_yes_carries_the_task_on() {
        let (planner, mut rx, dir) = planner_with_pending_change("task_yes");
        let audit = crate::safety::audit::AuditLog::new(&dir.join("audit.db")).unwrap();
        let mut gate = crate::safety::PermissionGate::new(
            Arc::new(EventBus::new()),
            Arc::new(Mutex::new(audit)),
            planner.awaiting.clone(),
        );
        let said = "rename the old logs";
        planner.handle_event(utterance(said)).await.unwrap();
        planner.handle_event(model_did("run_command ls ~/logs", said)).await.unwrap();
        planner.handle_event(command_ran("ls ~/logs", true, "old.log")).await.unwrap();
        drain(&mut rx);
        gate.ask_for_test(serde_json::json!([{ "type": "shell", "command": "mv ~/logs/old.log ~/logs/older.log" }])).await;
        planner.handle_event(utterance("yes")).await.unwrap();
        assert!(planner.in_task(), "still the same task");
        assert_eq!(*planner.last_said.lock().unwrap(), said);
        assert!(planner.told.lock().unwrap().iter().any(|t| t.contains("old.log")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Trash takes only what they asked about: the model choosing
    /// something else, as it did with Timeshift's view of the drive, is
    /// refused before anything is asked.
    #[test]
    fn only_what_they_asked_about_goes_to_the_trash() {
        assert!(asked_for("~/logs/2026-01.log", "clear out my old logs"));
        assert!(asked_for("~/Downloads/alpha.zip", "delete everything in my downloads"));
        assert!(asked_for("~/Downloads/report-final.pdf", "get rid of the pdfs"));
        assert!(asked_for("~/Projects/beta", "delete the beta project"));
        assert!(!asked_for("/run/timeshift/1/backup/@", "delete the old time shift and create a new one"));
        assert!(!asked_for("~/Documents/thesis.docx", "delete the old time shift and create a new one"));
        assert!(!asked_for("~/.config", "clean up my downloads"));
        assert!(!asked_for("~/Projects/beta", "delete the alpha project"));
    }

    /// A long task's history keeps its latest steps.
    #[test]
    fn a_long_task_keeps_its_latest_steps() {
        assert_eq!(latest("short", 10), "short");
        let kept = latest(&format!("{}é end", "x".repeat(50)), 8);
        assert!(kept.ends_with("é end") && kept.starts_with("(earlier steps left out)"), "{}", kept);
    }

    /// An app installed since MAVIS started opens by its program's name.
    #[test]
    fn a_program_on_path_can_be_opened() {
        assert_eq!(program_on_path("sh"), Some("sh".to_string()));
        assert_eq!(program_on_path("no-such-program-here"), None);
        assert_eq!(program_on_path("rm -rf"), None, "one plain word only");
    }

    /// Installing or updating software runs as root; looking doesn't.
    #[test]
    fn only_root_commands_get_the_password_prompt() {
        assert_eq!(with_root("pacman -Syu"), "pkexec pacman -Syu --noconfirm");
        assert_eq!(with_root("pacman -S alpha"), "pkexec pacman -S alpha --noconfirm");
        assert_eq!(with_root("pacman -Rns alpha"), "pkexec pacman -Rns alpha --noconfirm");
        assert_eq!(with_root("apt install alpha"), "pkexec apt install alpha -y");
        assert_eq!(with_root("systemctl restart alphad"), "pkexec systemctl restart alphad");
        for reads in ["pacman -Ss alpha", "pacman -Si alpha", "pacman -Qu", "checkupdates", "systemctl --user restart a", "apt list --upgradable"] {
            assert_eq!(with_root(reads), reads);
        }
    }

    /// "sudo pacman -Syu" waited for a "y" nobody could type: it gets the
    /// password box and the answer, like the bare command.
    #[test]
    fn sudo_package_commands_get_the_answer_too() {
        assert_eq!(with_root("sudo pacman -Syu"), "pkexec pacman -Syu --noconfirm");
        assert_eq!(with_root("sudo pacman -S alpha --noconfirm"), "pkexec pacman -S alpha --noconfirm");
        assert_eq!(with_root("sudo apt-get upgrade --yes"), "pkexec apt-get upgrade --yes");
        assert_eq!(with_root("sudo ls /root"), "sudo ls /root", "only what this knows is changed");
    }

    /// A web search, or a search in no named site, opens in the browser,
    /// never as an unknown "search" step or on the video site.
    #[tokio::test]
    async fn a_search_in_no_site_is_a_web_search() {
        let (planner, mut rx, dir) = planner_with_pending_change("web_search");
        for line in ["web_search alpha cinema", "search alpha cinema"] {
            planner.handle_event(utterance("search for alpha cinema")).await.unwrap();
            drain(&mut rx);
            planner.handle_event(model_did(line, "search for alpha cinema")).await.unwrap();
            let plan = plans(&mut rx).pop().expect("a plan").to_string();
            assert!(plan.contains("\"type\":\"app\"") || plan.contains("search site"), "{}: {}", line, plan);
            assert!(!plan.contains("\"type\":\"search\""), "{} left unresolved: {}", line, plan);
            assert!(!plan.contains("\"type\":\"play\""), "{}: {}", line, plan);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Full screen for an app that isn't open opens it first, then makes
    /// it full screen once its window is there.
    #[tokio::test]
    async fn full_screen_opens_the_app_first() {
        let (planner, mut rx, dir) = planner_with_pending_change("fullscreen_opens");
        let said = "make webby full screen";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("fullscreen Webby", said)).await.unwrap();
        let first = plans(&mut rx);
        assert!(first[0].to_string().contains("\"type\":\"app\""), "opened: {:?}", first);
        planner.handle_event(executor_told(&done("open Webby"))).await.unwrap();
        assert!(plans(&mut rx).is_empty(), "waits for the window");
        let webby = serde_json::json!([{"app_name": "webby", "window_title": "Home", "pid": 7, "id": 41}]);
        planner
            .handle_event(Event {
                source: "context_poller".into(),
                event_type: EventType::ContextUpdate,
                payload: serde_json::json!({ "open_windows": webby, "captured_at": 0 }),
                ..model_did("", "")
            })
            .await
            .unwrap();
        assert_eq!(plans(&mut rx)[0][0], serde_json::json!({"type": "fullscreen", "window": 41}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Try again" names nothing; the app named a moment ago still counts.
    #[tokio::test]
    async fn try_again_means_what_was_just_named() {
        let (planner, mut rx, dir) = planner_with_pending_change("try_again");
        planner.handle_event(utterance("open webby please")).await.unwrap();
        planner.handle_event(utterance("okay, try again")).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("open Webby", "okay, try again")).await.unwrap();
        assert_eq!(plans(&mut rx).len(), 1, "named just before");
        // Never named at all: still refused.
        planner.handle_event(utterance("okay, try again")).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("open Snapkeep", "okay, try again")).await.unwrap();
        assert!(plans(&mut rx).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An app named a moment ago isn't opened by whatever is said next.
    #[tokio::test]
    async fn an_app_named_before_is_opened_only_when_asked() {
        let (planner, mut rx, dir) = planner_with_pending_change("open_unasked");
        planner.handle_event(utterance("open webby please")).await.unwrap();
        for said in ["never mind that, I still need to work on it", "come start", "but not close, okay"] {
            planner.handle_event(utterance(said)).await.unwrap();
            drain(&mut rx);
            planner.handle_event(model_did("open Webby", said)).await.unwrap();
            assert!(plans(&mut rx).is_empty(), "opened for \"{}\"", said);
        }
        for said in ["open another one", "webby, please", "try it again"] {
            planner.handle_event(utterance("open webby please")).await.unwrap();
            planner.handle_event(utterance(said)).await.unwrap();
            drain(&mut rx);
            planner.handle_event(model_did("open Webby", said)).await.unwrap();
            assert_eq!(plans(&mut rx).len(), 1, "not opened for \"{}\"", said);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn waiting_updates_are_counted_and_named() {
        use crate::privileged::packages::updates::Pending;
        let pending = |name: &str| Pending { name: name.into(), old: Some("1.0".into()), new: Some("1.1".into()), removed: false };
        assert_eq!(waiting_told(&[], false), "No updates are waiting.");
        assert_eq!(waiting_told(&[pending("alpha")], false), "1 update is waiting: alpha 1.0 to 1.1.");
        // Seventeen, as a usual week brings, are all named.
        let week: Vec<Pending> = (0..17).map(|i| pending(&format!("p{}", i))).collect();
        let told = waiting_told(&week, true);
        assert!(told.starts_with("17 updates are waiting as of the last sync"), "{}", told);
        assert!(told.contains("p16 1.0 to 1.1") && !told.contains("not named"), "{}", told);
        let many: Vec<Pending> = (0..35).map(|i| pending(&format!("p{}", i))).collect();
        let told = waiting_told(&many, false);
        assert!(told.contains("p29 1.0 to 1.1") && !told.contains("p30") && told.ends_with(", plus 5 not named here."), "{}", told);
    }

    /// A long outcome, like a list of updates, gets room to be said whole.
    #[test]
    fn long_outcomes_get_room() {
        assert_eq!(tell_tokens("Done."), 96);
        assert!(tell_tokens(&"alpha 1.0 to 1.1, ".repeat(17)) > 96);
        assert_eq!(tell_tokens(&"x".repeat(5000)), 320);
    }

    #[test]
    fn when_the_last_talk_was_is_said_plainly() {
        let now = chrono::Local::now().with_timezone(&chrono::Utc);
        assert_eq!(when_it_was(now - chrono::Duration::minutes(10), now), "a little while ago");
        let yesterday = when_it_was(now - chrono::Duration::days(1), now);
        assert!(yesterday.starts_with("yesterday ") || yesterday == "last night", "{}", yesterday);
        assert!(when_it_was(now - chrono::Duration::days(3), now).starts_with("on "));
        let long_ago = when_it_was(now - chrono::Duration::days(40), now);
        assert!(long_ago.starts_with("on ") && long_ago.chars().any(|c| c.is_ascii_digit()), "{}", long_ago);
    }

    #[test]
    fn a_command_ending_mavis_is_known() {
        assert!(ends_mavis("pkill -f mavis_core"));
        assert!(ends_mavis("kill $(pgrep -f mavis.worker)"));
        assert!(ends_mavis("systemctl --user stop mavis-key"));
        assert!(!ends_mavis("pkill alpha"));
        assert!(!ends_mavis("ls ~/Projects/MAVIS"));
        assert!(!ends_mavis("grep -n stop ~/Projects/MAVIS/README.md"));
        assert!(reaches_own_socket("echo '\"Update\"' | socat - UNIX-CONNECT:/run/mavis/root.sock"));
        assert!(!reaches_own_socket("ls /run/user/1000"));
    }

    #[test]
    fn a_spelled_name_is_read_letter_by_letter() {
        assert_eq!(spelled("my name is Manov. M-A-N-A-V is how it is spelled.").as_deref(), Some("MANAV"));
        assert_eq!(spelled("it's alpha, A L P H A").as_deref(), Some("ALPHA"));
        assert_eq!(spelled("call me Sam"), None);
        assert_eq!(spelled("a well-known x-ray"), None);
    }

    /// "Stop" ends a task: its next step, arriving afterwards, isn't run.
    #[tokio::test]
    async fn stop_ends_a_task() {
        let (planner, mut rx, dir) = planner_with_pending_change("stop_task");
        let task = utterance("tidy my downloads");
        planner.handle_event(task.clone()).await.unwrap();
        planner.handle_event(model_did("run_command ls ~/Downloads", "tidy my downloads")).await.unwrap();
        planner.handle_event(command_ran("ls ~/Downloads", true, "a.pdf")).await.unwrap();
        drain(&mut rx);
        planner.handle_event(utterance("stop")).await.unwrap();
        planner.handle_event(model_did("stop", "stop")).await.unwrap();
        assert!(!planner.in_task());
        drain(&mut rx);
        // The task's next step, worked out before the stop.
        let mut late = model_did("run_command mv ~/Downloads/a.pdf ~/Documents", "tidy my downloads");
        late.payload["intent_id"] = serde_json::json!(task.id.to_string());
        planner.handle_event(late).await.unwrap();
        assert!(plans(&mut rx).is_empty(), "not run after stop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Something else said while MAVIS is asking ends the task the
    /// question was for.
    #[tokio::test]
    async fn something_new_while_asking_ends_the_task() {
        let (planner, mut rx, dir) = planner_with_pending_change("task_moved_on");
        let audit = crate::safety::audit::AuditLog::new(&dir.join("audit.db")).unwrap();
        let mut gate = crate::safety::PermissionGate::new(
            Arc::new(EventBus::new()),
            Arc::new(Mutex::new(audit)),
            planner.awaiting.clone(),
        );
        planner.handle_event(utterance("update my system")).await.unwrap();
        planner.handle_event(model_did("run_command pacman -Syu", "update my system")).await.unwrap();
        gate.ask_for_test(serde_json::json!([{ "type": "shell", "command": "pkexec pacman -Syu" }])).await;
        planner.handle_event(utterance("open webby")).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("open Webby", "open webby")).await.unwrap();
        assert!(!planner.in_task(), "moved on");
        assert_eq!(*planner.last_said.lock().unwrap(), "open webby");
        assert_eq!(plans(&mut rx).len(), 1, "and it's done");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A part that's already so ("already on workspace 2") doesn't stop the
    /// rest of the request.
    #[tokio::test]
    async fn a_part_already_done_doesnt_stop_the_rest() {
        let (planner, mut rx, dir) = planner_with_pending_change("already_part");
        planner.working.write().await.active_workspace = Some(2);
        let said = "go to workspace 2 and open webby";
        planner.handle_event(utterance(said)).await.unwrap();
        drain(&mut rx);
        planner.handle_event(model_did("workspace 2\nopen Webby", said)).await.unwrap();
        let ran = plans(&mut rx);
        assert_eq!(ran.len(), 1, "webby still opened: {:?}", ran);
        assert!(ran[0].to_string().contains("\"type\":\"app\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each part keeps the call written for it.
    #[test]
    fn each_part_keeps_its_own_call() {
        let call = "<tool_call>\n{\"name\": \"workspace\", \"arguments\": {\"number\": 2}}\n</tool_call>\n<tool_call>\n{\"name\": \"mute\", \"arguments\": {}}\n</tool_call>";
        let parts = split_calls("workspace 2\nmute", call);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].0, "workspace 2");
        assert!(parts[0].1.contains("\"workspace\"") && !parts[0].1.contains("mute"));
        assert!(parts[1].1.starts_with("<tool_call>") && parts[1].1.contains("\"mute\""));
        assert_eq!(split_calls("mute", "mute"), vec![("mute".to_string(), "mute".to_string())]);
    }

    /// Something new said drops what was left of the last request.
    #[tokio::test]
    async fn a_new_request_drops_the_parts_left() {
        let (planner, mut rx, dir) = planner_with_pending_change("parts_dropped");
        planner.handle_event(model_did("workspace 2\nopen Webby", "workspace 2 then webby")).await.unwrap();
        assert_eq!(planner.steps_left.lock().unwrap().len(), 1);
        planner.handle_event(utterance("never mind")).await.unwrap();
        assert!(planner.steps_left.lock().unwrap().is_empty());
        drain(&mut rx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file name heard a little off finds the file it meant.
    #[test]
    fn a_misheard_file_name_finds_the_file() {
        let home = std::env::temp_dir().join(format!("mavis-like-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        std::fs::create_dir_all(home.join(".hidden")).unwrap();
        std::fs::write(home.join("notes-test.txt"), "").unwrap();
        std::fs::write(home.join(".hidden").join("notes-test.txt"), "").unwrap();
        let missing = missing_names("cat: 'Notes Test': No such file or directory", "cat 'Notes Test'");
        assert_eq!(missing, vec!["Notes Test".to_string()]);
        let found = like_named(&missing, &home);
        assert_eq!(found, vec![home.join("notes-test.txt").display().to_string()], "hidden ones are skipped");
        let found = like_named(&["/x/downwards".to_string()], &home);
        assert_eq!(found, vec![home.join("Downloads").display().to_string()]);
        let found = like_named(&["Notes Text Log On".to_string()], &home);
        assert_eq!(found, vec![home.join("notes-test.txt").display().to_string()], "a word misheard");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// "Could you…" then the rest: the answer to the first half is dropped,
    /// the one to the whole request is acted on.
    #[tokio::test]
    async fn half_a_request_is_not_answered() {
        let (planner, mut rx, dir) = planner_with_pending_change("halves");
        let first = utterance("could you");
        let mut rest = utterance("open the file manager");
        rest.payload["continues"] = serde_json::json!(true);
        planner.handle_event(first.clone()).await.unwrap();
        planner.handle_event(rest.clone()).await.unwrap();
        drain(&mut rx);
        let answer = |id: uuid::Uuid| Event {
            payload: serde_json::json!({"type": "response", "result": {"content": "Sure."}, "intent_id": id.to_string()}),
            ..model_did("", "")
        };
        planner.handle_event(answer(first.id)).await.unwrap();
        assert!(!drain(&mut rx).iter().any(|e| e.event_type == EventType::PlanReady), "half a request");
        planner.handle_event(answer(rest.id)).await.unwrap();
        assert!(drain(&mut rx).iter().any(|e| e.event_type == EventType::PlanReady));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whatever the model picks is checked before anything runs.
    /// Answers about the system come from the Sentinel's record when the
    /// model asks for them.
    #[tokio::test]
    async fn system_changes_are_answered_from_the_record() {
        let (planner, mut rx, dir) = planner_with_pending_change("changes");
        let said = |rx: &mut tokio::sync::broadcast::Receiver<Event>| -> Vec<String> {
            drain(rx)
                .into_iter()
                .filter(|e| e.event_type == EventType::WorkerRequest)
                .flat_map(|e| told(&e))
                .collect()
        };
        planner.handle_event(model_did("system_changes 7", "what changed lately")).await.unwrap();
        let answer = said(&mut rx);
        assert_eq!(answer.len(), 1, "{:?}", answer);
        assert!(answer[0].contains("alphawm"), "{}", answer[0]);
        planner.handle_event(model_did("update_details", "and that update?")).await.unwrap();
        assert!(said(&mut rx)[0].contains("alphawm"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With a question open the model sees it and may answer it; its
    /// answer goes to the gate.
    #[tokio::test]
    async fn an_open_question_is_answered_through_the_model() {
        let (planner, mut rx, dir) = planner_with_pending_change("question");
        let audit = crate::safety::audit::AuditLog::new(&dir.join("audit.db")).unwrap();
        let mut gate = crate::safety::PermissionGate::new(
            Arc::new(EventBus::new()),
            Arc::new(Mutex::new(audit)),
            planner.awaiting.clone(),
        );
        gate.ask_for_test(serde_json::json!([{ "type": "shell", "command": "mv notes.txt old.txt" }])).await;

        planner.handle_event(utterance("yeah go on")).await.unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        let actions = asked.payload["actions"].to_string();
        assert!(actions.contains("confirm") && actions.contains("cancel"), "{}", actions);
        let waiting = facts(&asked, "waiting");
        assert!(waiting.len() == 1 && waiting[0].contains("run mv notes.txt old.txt"), "{:?}", waiting);

        planner.handle_event(model_did("confirm", "yeah go on")).await.unwrap();
        let answer = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::Confirmation).unwrap();
        assert_eq!(answer.payload["approved"], true);

        gate.answer_for_test(false).await;
        planner.handle_event(utterance("hello")).await.unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert!(!asked.payload["actions"].to_string().contains("\"confirm"), "closed again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stop_goes_quiet_without_a_word() {
        let (planner, mut rx, dir) = planner_with_pending_change("stop");
        planner.handle_event(model_did("stop", "stop")).await.unwrap();
        let events = drain(&mut rx);
        assert!(events.iter().any(|e| e.event_type == EventType::TtsInterrupt));
        assert!(!events.iter().any(|e| e.payload.to_string().contains("\"say\"")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whatever the model picks is checked before anything runs. What can't
    /// be done goes back to the model as a result to tell.
    #[tokio::test]
    async fn the_models_action_is_checked_before_it_runs() {
        let (planner, mut rx, dir) = planner_with_pending_change("act");
        let cases = [
            ("undo", "undo that"),
            ("bluetooth_off", "kill the bluetooth"),
            ("logout", "sign me out now"),
            ("volume_set 40", "forty percent volume"),
            ("volume_set 140", "louder"),
            ("open About Desk", "what is open on workspace one"),
            ("format_disk", "wipe it"),
            ("volume_up 5", "louder"),
            ("volume_set <80>.", "turn it down to 80"),
        ];
        // Each turn: the plan that runs, or the result handed back to the model.
        let mut turns: Vec<Result<serde_json::Value, String>> = Vec::new();
        for (action, said) in cases {
            planner.handle_event(model_did(action, said)).await.unwrap();
            let events = drain(&mut rx);
            let result = events
                .iter()
                .find(|e| e.event_type == EventType::WorkerRequest)
                .and_then(|e| told(e).into_iter().next());
            let plan = events.iter().find(|e| e.event_type == EventType::PlanReady).map(|e| e.payload["plan"].clone());
            turns.push(match (plan, result) {
                (Some(plan), None) => Ok(plan),
                (None, Some(result)) => Err(result),
                other => panic!("{}: {:?}", action, other),
            });
        }
        let plan = |i: usize| turns[i].clone().unwrap();
        let told = |i: usize| turns[i].clone().unwrap_err();
        assert_eq!(plan(0), serde_json::json!([{"type": "undo"}]), "undo's result is told once known");
        assert_eq!((plan(1)[0]["op"].as_str(), plan(1)[1]["type"].as_str()), (Some("bluetooth_off"), Some("tell")));
        assert_eq!(plan(2)[0]["type"], "tell", "told before the session ends");
        assert_eq!((plan(3)[0]["value"].as_u64(), plan(3)[1]["fact"].as_str()), (Some(40), Some("You have just done this for them: set the speaker volume in percent (40).")));
        assert!(told(4).contains("between 0 and 100"));
        assert!(told(5).contains("never named"), "an app nobody named");
        assert!(told(6).contains("isn't one of your actions"));
        assert!(told(7).contains("isn't a form"), "an argument it doesn't take");
        assert_eq!(plan(8)[0]["value"].as_u64(), Some(80), "the menu's form is read too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What other parts of MAVIS need said (a question, a warning) goes to
    /// the model to tell, never as a fixed sentence.
    #[tokio::test]
    async fn a_fact_from_elsewhere_is_told_by_the_model() {
        let (planner, mut rx, dir) = planner_with_pending_change("tell");
        let tell = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "stt".into(),
            event_type: EventType::Tell,
            payload: serde_json::json!({"fact": "the mic is too quiet"}),
        };
        planner.handle_event(tell).await.unwrap();
        let events = drain(&mut rx);
        assert!(!events.iter().any(|e| e.event_type == EventType::PlanReady));
        let asked = events.iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert_eq!(told(asked), ["the mic is too quiet"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Something done with nothing left is told straight away, with
    /// nothing more to pick; the same action twice is never done again.
    #[tokio::test]
    async fn one_request_can_take_several_actions() {
        let (planner, mut rx, dir) = planner_with_pending_change("several");
        planner.handle_event(utterance("switch to workspace 3")).await.unwrap();
        drain(&mut rx);
        planner.handle_event(executor_told(&done("workspace 3"))).await.unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert!(told(&asked)[0].contains("switch to a workspace (3)"));
        assert_eq!(asked.payload["actions"], serde_json::json!([]));
        planner.handle_event(model_did("mute", "and mute it")).await.unwrap();
        assert!(drain(&mut rx).iter().any(|e| e.event_type == EventType::PlanReady));
        planner.handle_event(model_did("mute", "and mute it")).await.unwrap();
        assert!(!drain(&mut rx).iter().any(|e| e.event_type == EventType::PlanReady), "not done twice");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A name is learned when the model hears one given, and only a name
    /// that was actually said.
    #[tokio::test]
    async fn a_name_is_learned_only_as_said() {
        let (planner, mut rx, dir) = planner_with_pending_change("name");
        planner.handle_event(model_did("user_name robin", "you can call me robin")).await.unwrap();
        assert_eq!(planner.working.read().await.user_name.as_deref(), Some("Robin"));
        drain(&mut rx);
        planner.handle_event(model_did("user_name Alex", "you can call me whatever")).await.unwrap();
        assert_eq!(planner.working.read().await.user_name.as_deref(), Some("Robin"), "never invented");
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert!(told(&asked)[0].contains("isn't a name they said"));
        // Spelled out, the spelling is the name; other letters aren't.
        planner.handle_event(model_did("user_name Manov", "my name is Manov. M-A-N-A-V is how it is spelled.")).await.unwrap();
        assert_eq!(planner.working.read().await.user_name.as_deref(), Some("Manav"));
        planner.handle_event(model_did("user_name Sam", "I'm Sam, from the U.S.A.")).await.unwrap();
        assert_eq!(planner.working.read().await.user_name.as_deref(), Some("Sam"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command's output goes back to the work model, which answers from
    /// it or runs another; every output so far goes with it.
    #[tokio::test]
    async fn a_commands_output_is_answered_from_and_steps_are_limited() {
        let (planner, mut rx, dir) = planner_with_pending_change("command");
        planner.handle_event(model_did("run_command df -h /home", "how much space is left")).await.unwrap();
        let plan = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::PlanReady).unwrap();
        assert_eq!(plan.payload["plan"], serde_json::json!([{"type": "shell", "command": "df -h /home", "description": "df -h /home"}]));
        let done = |n: usize| Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "executor".into(),
            event_type: EventType::ActionComplete,
            payload: serde_json::json!({"action_type": "shell", "description": "df -h /home", "success": true, "output": format!("aaa {}", n)}),
        };
        for step in 1..=3 {
            planner.handle_event(done(step)).await.unwrap();
            let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
            let note = asked.payload["messages"][0]["content"].as_str().unwrap();
            assert!((1..=step).all(|n| note.contains(&format!("printed:\naaa {}", n))), "{}", note);
            assert_eq!(asked.payload["task"], true);
            assert!(asked.payload["actions"].as_array().is_some_and(|a| !a.is_empty()), "step {}", step);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A search or list that found nothing ends with 1 and prints nothing:
    /// told as nothing matching, not as a failure.
    #[tokio::test]
    async fn exit_one_with_nothing_printed_is_nothing_found() {
        let (planner, mut rx, dir) = planner_with_pending_change("found_nothing");
        planner.handle_event(model_did("run_command alpha -Qu", "anything to update?")).await.unwrap();
        drain(&mut rx);
        planner
            .handle_event(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "executor".into(),
                event_type: EventType::ActionComplete,
                payload: serde_json::json!({"action_type": "shell", "description": "alpha -Qu", "success": false, "error": "exit 1: "}),
            })
            .await
            .unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        let fact = asked.payload["messages"][0]["content"].as_str().unwrap();
        assert!(fact.contains("nothing matched") && !fact.contains("-Qu` failed"), "{}", fact);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Right after MAVIS was talked over, "stop" means that: nothing more
    /// is stopped, and no music is paused.
    #[tokio::test]
    async fn stop_right_after_being_talked_over_does_nothing_more() {
        let (planner, mut rx, dir) = planner_with_pending_change("cut_off");
        let interrupt = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "intent_router".into(),
            event_type: EventType::TtsInterrupt,
            payload: serde_json::json!({"reason": "user_spoke"}),
        };
        planner.handle_event(interrupt).await.unwrap();
        planner.handle_event(model_did("stop", "MAVIS, stop.")).await.unwrap();
        assert!(!drain(&mut rx).iter().any(|e| e.payload.to_string().contains("media_pause")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Usage is a fact, not an action; a device that isn't paired is
    /// said so, never guessed.
    #[tokio::test]
    async fn usage_is_a_fact_and_unknown_devices_are_named() {
        let (planner, _rx, dir) = planner_with_pending_change("usage");
        let usage = planner.action_plan("system_usage", "what's using my memory?").await;
        assert!(format!("{:?}", usage).contains("isn't one of your actions"), "{:?}", usage);
        let memory = planner.build_working_memory("hello", uuid::Uuid::new_v4(), None).await;
        assert!(memory.iter().any(|m| m["content"].as_str().is_some_and(|c| c.contains("Memory: "))), "{:?}", memory);
        let device = planner.action_plan("bluetooth_connect Gadget Nine", "connect to gadget nine").await;
        assert!(format!("{:?}", device).contains("no paired Bluetooth device is called"), "{:?}", device);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the computer is goes apart from how it is now: as "system"
    /// too, it filled the note beside the question and cut off the rest.
    #[tokio::test]
    async fn what_the_computer_is_is_kept_apart_from_its_state() {
        let (planner, _rx, dir) = planner_with_pending_change("machine");
        let memory = planner.build_working_memory("hello", uuid::Uuid::new_v4(), None).await;
        let says = |source: &str, text: &str| {
            memory.iter().any(|m| m["source"] == source && m["content"].as_str().is_some_and(|c| c.contains(text)))
        };
        if system_profile().is_some() {
            assert!(says("machine", "This computer runs"), "{:?}", memory);
            assert!(!says("system", "This computer runs"), "{:?}", memory);
        }
        assert!(says("system", "Memory: "), "{:?}", memory);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn acknowledgements_come_from_config_and_vary() {
        let text = "[persona]\nacknowledgements = \"On it. | One sec. |\"\nacknowledge_after_ms = \"1500\"\n";
        let a = Acknowledge::from_config(text);
        assert_eq!(a.lines, ["On it.", "One sec."]);
        assert_eq!(a.after, std::time::Duration::from_millis(1500));
        let first = a.pick();
        assert_ne!(a.pick(), first, "not the same line twice running");
        assert!(!Acknowledge::from_config("[persona]\nacknowledge_after_ms = \"0\"\n").on());
    }

    /// A slow answer gets a quick line, kept out of the conversation; an
    /// answer in time gets none.
    #[tokio::test]
    async fn a_slow_answer_is_acknowledged_once() {
        let (mut planner, mut rx, dir) = planner_with_pending_change("ack");
        planner.acknowledge = Acknowledge {
            lines: vec!["On it.".into()],
            after: std::time::Duration::from_millis(50),
            ..Default::default()
        };
        planner.handle_event(utterance("how much disk is free")).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let said: Vec<Event> = drain(&mut rx).into_iter().filter(|e| e.event_type == EventType::PlanReady).collect();
        assert_eq!(said.len(), 1);
        assert_eq!(said[0].payload["aside"], true);

        let answer = |id: uuid::Uuid| Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "worker".into(),
            event_type: EventType::WorkerResponse,
            payload: serde_json::json!({"type": "response", "result": {"content": "Nine thirty."}, "intent_id": id.to_string()}),
        };
        let asked = utterance("what time is it");
        planner.handle_event(asked.clone()).await.unwrap();
        planner.handle_event(answer(asked.id)).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let asides = drain(&mut rx).into_iter().filter(|e| e.payload["aside"] == true).count();
        assert_eq!(asides, 0, "answered in time");

        // The answer to something else doesn't count.
        let asked = utterance("what's the weather");
        planner.handle_event(asked).await.unwrap();
        planner.handle_event(answer(uuid::Uuid::new_v4())).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let asides = drain(&mut rx).into_iter().filter(|e| e.payload["aside"] == true).count();
        assert_eq!(asides, 1, "still waiting on its own answer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command chosen isn't the answer yet: it may run a while, so
    /// "one moment" still comes.
    #[tokio::test]
    async fn a_command_chosen_still_gets_one_moment() {
        let (mut planner, mut rx, dir) = planner_with_pending_change("ack_cmd");
        planner.acknowledge = Acknowledge {
            lines: vec!["On it.".into()],
            after: std::time::Duration::from_millis(80),
            ..Default::default()
        };
        let asked = utterance("how many updates are there");
        planner.handle_event(asked.clone()).await.unwrap();
        planner
            .handle_event(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "worker".into(),
                event_type: EventType::WorkerResponse,
                payload: serde_json::json!({"type": "command", "command": "run_command checkupdates", "intent_id": asked.id.to_string()}),
            })
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(160)).await;
        let asides = drain(&mut rx).into_iter().filter(|e| e.payload["aside"] == true).count();
        assert_eq!(asides, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Once the outcome is known, its wording comes within a second: no
    /// "one moment" in front of it.
    #[tokio::test]
    async fn a_known_outcome_gets_no_one_moment() {
        let (mut planner, mut rx, dir) = planner_with_pending_change("ack_told");
        planner.acknowledge = Acknowledge {
            lines: vec!["On it.".into()],
            after: std::time::Duration::from_millis(80),
            ..Default::default()
        };
        planner.handle_event(utterance("which updates are waiting")).await.unwrap();
        planner.report("which updates are waiting", "17 updates are waiting: alpha, beta.").await;
        tokio::time::sleep(std::time::Duration::from_millis(160)).await;
        let asides = drain(&mut rx).into_iter().filter(|e| e.payload["aside"] == true).count();
        assert_eq!(asides, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The app MAVIS just opened can be closed without naming it again.
    #[tokio::test]
    async fn the_app_just_opened_needs_no_name() {
        let (planner, _rx, dir) = planner_with_pending_change("just_opened");
        *planner.last_opened.lock().unwrap() = Some("Webby".into());
        let step = planner.action_plan("close Webby", "close whatever you just opened").await;
        assert!(!format!("{:?}", step).contains("never named"), "{:?}", step);
        let step = planner.action_plan("close Surfy", "close whatever you just opened").await;
        assert!(format!("{:?}", step).contains("never named"), "{:?}", step);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A root command that failed (perhaps a closed password box) is told,
    /// not tried again another way.
    #[tokio::test]
    async fn a_failed_root_command_is_not_tried_again() {
        let (planner, mut rx, dir) = planner_with_pending_change("root");
        planner.handle_event(model_did("run_command sudo alpha -Sy", "update alpha")).await.unwrap();
        drain(&mut rx);
        planner
            .handle_event(Event {
                id: uuid::Uuid::new_v4(),
                timestamp: chrono::Utc::now(),
                source: "executor".into(),
                event_type: EventType::ActionComplete,
                payload: serde_json::json!({"action_type": "shell", "description": "sudo alpha -Sy", "success": false, "error": "exit 126: dismissed"}),
            })
            .await
            .unwrap();
        let asked = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert!(told(&asked)[0].contains("failed: exit 126"));
        assert!(asked.payload["actions"].as_array().is_some_and(|a| a.is_empty()), "only a reply");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A failed action is told by the model, with the reason.
    #[tokio::test]
    async fn a_failure_is_told_in_the_models_words() {
        let (planner, mut rx, dir) = planner_with_pending_change("failed");
        planner.handle_event(utterance("brighter please")).await.unwrap();
        drain(&mut rx);
        let done = Event {
            id: uuid::Uuid::new_v4(),
            timestamp: chrono::Utc::now(),
            source: "executor".into(),
            event_type: EventType::ActionComplete,
            payload: serde_json::json!({"action_type": "system", "success": false, "error": "no backlight found\ndetails"}),
        };
        planner.handle_event(done).await.unwrap();
        let request = drain(&mut rx).into_iter().find(|e| e.event_type == EventType::WorkerRequest).unwrap();
        assert_eq!(request.payload["text"], "brighter please");
        assert!(request.payload["actions"].as_array().is_some_and(|a| a.is_empty()), "only a reply");
        let fact = told(&request).join(" ");
        assert!(fact.contains("no backlight found") && !fact.contains("details"), "{}", fact);
        let _ = std::fs::remove_dir_all(&dir);
    }

    mod media {
            use super::*;

        fn app(name: &str, exec: &str, opens: &[&str]) -> AppEntry {
            AppEntry {
                name: name.into(),
                exec: exec.into(),
                opens_links: opens.iter().any(|m| m.ends_with("/https")),
                opens: opens.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }
        }

        fn sites() -> (Site, Site) {
            let mut video = Site::new("Tube", "https://tube.test/results?q={query}");
            video.result_marker = Some("\"id\":\"".into());
            video.play_url = Some("https://tube.test/watch?v={id}".into());
            (video, Site::new("", "https://find.test/?q={query}"))
        }

        fn apps() -> Vec<AppEntry> {
            vec![
                app("Webby", "webby --new", &["text/html", "x-scheme-handler/https"]),
                app("Tunes", "tunes", &["x-scheme-handler/tunes"]),
                app("Player", "player", &["audio/mpeg", "video/mp4"]),
                app("Notes", "notes", &[]),
            ]
        }

        async fn resolved(plan: serde_json::Value, media: &Media) -> serde_json::Value {
            let mut plan = plan;
            resolve_media(&mut plan, &apps(), media).await;
            plan
        }

        #[test]
        fn config_gives_the_sites() {
            let text = "[media]\nsite_name = \"Tube\"\nsearch_url = \"https://tube.test/r?q={query}\"\n\
                        result_marker = '\"id\":\"'\nplay_url = \"https://tube.test/w?v={id}\"\n\
                        [web]\nsearch_url = \"https://find.test/?q={query}\"\n";
            let site = Site::from_config(text, "media").unwrap();
            assert_eq!(site.name, "Tube");
            assert_eq!(site.result_marker.as_deref(), Some("\"id\":\""));
            assert_eq!(site.search("lo fi"), "https://tube.test/r?q=lo+fi");
            assert!(Site::from_config(text, "web").is_some());
            assert!(Site::from_config("[media]\nsearch_url = \"no placeholder\"", "media").is_none());
        }

        #[test]
        fn the_shipped_config_has_both_sites() {
            let text = crate::listen::config_text().unwrap();
            let play = Site::from_config(&text, "media").unwrap();
            assert!(play.result_marker.is_some() && play.play_url.is_some());
            assert!(Site::from_config(&text, "web").is_some());
        }

        #[test]
        fn the_top_result_is_read_after_the_marker() {
            assert_eq!(id_after(r#"{"ad":"x"},{"id":"u9Dg-g7t2l4","t""#, "\"id\":\"").as_deref(), Some("u9Dg-g7t2l4"));
            assert_eq!(id_after("<html>consent</html>", "\"id\":\""), None);
        }

        #[tokio::test]
        async fn a_browser_gets_the_site_and_the_site_name_is_not_searched() {
            let (video, web) = sites();
            let media = Media::with_sites(Some(video), Some(web), None);
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunbeam on tube", "app": "Webby"}]), &media).await;
            assert_eq!(plan[0]["target"], "webby");
            assert_eq!(plan[0]["args"], serde_json::json!(["--new", "https://tube.test/results?q=sunbeam"]));
            assert_eq!(plan[1]["type"], "note", "the search page instead of playing is told");

            // No app, nothing remembered: the default browser.
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunbeam"}]), &media).await;
            assert_eq!(plan[0]["target"], "https://tube.test/results?q=sunbeam");

            let plan = resolved(serde_json::json!([{"type": "search", "query": "rust traits"}]), &media).await;
            assert_eq!(plan[0]["target"], "https://find.test/?q=rust+traits");
            assert_eq!(plan.as_array().unwrap().len(), 1, "a search as asked has nothing to tell");
        }

        #[tokio::test]
        async fn an_app_with_its_own_link_type_gets_a_search() {
            let media = Media::with_sites(Some(sites().0), None, None);
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunbeam by the band", "app": "Tunes"}]), &media).await;
            assert_eq!(plan[0]["args"], serde_json::json!(["tunes:search:sunbeam%20by%20the%20band"]));
            // Named the way a site would be: "search tunes for sunbeam".
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunbeam", "on": "tunes", "search_only": true}]), &media).await;
            assert_eq!(plan[0]["target"], "tunes");
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunbeam", "on": "elsewhere", "search_only": true}]), &media).await;
            assert_eq!(plan[0]["type"], "note");
            assert!(plan[0]["text"].as_str().unwrap().contains("elsewhere"));
        }

        #[tokio::test]
        async fn naming_the_site_or_the_web_uses_a_browser() {
            let dir = std::env::temp_dir().join(format!("mavis-site-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let (video, web) = sites();
            let media = Media::with_sites(Some(video), Some(web), Some(dir.join("media_app")));
            resolved(serde_json::json!([{"type": "play", "query": "sunbeam", "app": "Tunes"}]), &media).await;
            // Tunes is remembered, but "on tube" means the site, in a browser.
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunrise on tube"}]), &media).await;
            assert_eq!(plan[0]["target"], "https://tube.test/results?q=sunrise", "{}", plan);
            // "search the web for X": a web search, not "I don't know how".
            let plan = resolved(serde_json::json!([{"type": "play", "query": "cats", "on": "the web", "search_only": true}]), &media).await;
            assert_eq!(plan[0]["target"], "https://find.test/?q=cats");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn only_link_only_apps_get_a_search_link() {
            let term = app("Term", "term", &["text/plain", "inode/directory", "x-scheme-handler/term"]);
            assert!(own_scheme(&term).is_none());
            assert_eq!(own_scheme(&apps()[1]), Some("tunes"));
        }

        #[tokio::test]
        async fn an_app_that_cannot_search_is_opened_and_says_so() {
            let media = Media::with_sites(Some(sites().0), None, None);
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunbeam", "app": "Notes"}]), &media).await;
            assert_eq!(plan[0]["args"], serde_json::json!([]));
            assert_eq!(plan[1]["type"], "note");
            assert!(plan[1]["text"].as_str().unwrap().contains("Notes"));
        }

        #[tokio::test]
        async fn the_app_last_asked_for_is_used_next_time() {
            let dir = std::env::temp_dir().join(format!("mavis-media-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let media = Media::with_sites(Some(sites().0), None, Some(dir.join("media_app")));
            resolved(serde_json::json!([{"type": "play", "query": "sunbeam", "app": "Webby"}]), &media).await;
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunrise"}]), &media).await;
            assert_eq!(plan[0]["target"], "webby", "{}", plan);
            // An app that couldn't play it isn't remembered.
            resolved(serde_json::json!([{"type": "play", "query": "x", "app": "Notes"}]), &media).await;
            let plan = resolved(serde_json::json!([{"type": "play", "query": "sunrise"}]), &media).await;
            assert_eq!(plan[0]["target"], "webby");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_media_file_is_found_by_its_words() {
            let dir = std::env::temp_dir().join(format!("mavis-music-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join("Pop")).unwrap();
            std::fs::write(dir.join("Pop/The Band - Sunbeam.mp3"), b"").unwrap();
            std::fs::write(dir.join("Sunbeam notes.txt"), b"").unwrap();
            let found = find_media_file("sunbeam by the band", std::slice::from_ref(&dir)).unwrap();
            assert!(found.ends_with("Pop/The Band - Sunbeam.mp3"));
            assert!(find_media_file("sunrise", std::slice::from_ref(&dir)).is_none());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }


    #[test]
    fn what_a_plan_says_is_read_from_lists_too() {
        let plan = serde_json::json!([{"type": "workspace", "index": 2}, {"type": "say", "text": "Workspace 2."}]);
        assert_eq!(plan_says(&plan), "Workspace 2.");
        assert_eq!(plan_says(&serde_json::json!({"type": "say", "text": "Yes?"})), "Yes?");
    }

    /// The model may only name apps or sites the user mentioned.
    #[test]
    fn targets_must_come_from_what_was_said() {
        let mut apps = desktop_apps();
        apps.push(AppEntry { name: "About Desk".into(), exec: "desk-about".into(), ..Default::default() });
        apps.push(AppEntry { name: "Snapkeep".into(), exec: "snapkeep-launcher".into(), ..Default::default() });
        assert!(grounded("webby", "kill the browser", &apps), "described by kind");
        assert!(grounded("Snapkeep", "shut snap keep", &apps), "said as two words");
        assert!(!grounded("About Desk", "Which window is on the second workspace?", &apps));
        assert!(!grounded("Webby", "Tell me about the latest updates.", &apps));
    }

    /// Every action the model is shown can be carried out, and the menu
    /// names each once.
    #[test]
    fn the_action_menu_matches_the_catalogue() {
        let menu = action_menu(false);
        assert_eq!(menu.len(), ACTIONS.len() - 2, "confirm and cancel only with a question open");
        assert_eq!(action_menu(true).len(), ACTIONS.len());
        assert!(menu.contains(&"volume_set <0-100>: set the speaker volume in percent".to_string()));
        let mut names: Vec<&str> = ACTIONS.iter().map(|a| a.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), ACTIONS.len(), "names are unique");
    }

    /// Apps are known by the desktop's own means: a window by its app id or
    /// class, whatever the program or name; an app's actions open by name.
    #[test]
    fn apps_are_known_by_their_desktop_entries() {
        let surfy = AppEntry {
            name: "Surfy".into(),
            exec: "flatpak run org.example.Surfy".into(),
            id: "org.example.Surfy".into(),
            window_class: "SurfyMain".into(),
            actions: vec![("New Private Window".into(), "flatpak run org.example.Surfy --private".into())],
            ..Default::default()
        };
        let window = |app: &str| window(app, "alpha", 1, false);
        assert!(app_owns(Some(&surfy), "", &window("org.example.Surfy")), "by its id, though it runs through flatpak");
        assert!(app_owns(Some(&surfy), "", &window("surfymain")), "by its window class");
        assert!(!app_owns(Some(&surfy), "", &window("org.example.Other")));

        let apps = [surfy];
        let plan = open_plan("Surfy: New Private Window", &apps).unwrap();
        assert_eq!((plan[0]["target"].as_str(), plan[0]["args"][2].as_str()), (Some("flatpak"), Some("--private")));
        assert!(grounded("Surfy: New Private Window", "open a private window in surfy", &apps));
        assert!(!grounded("Surfy: New Private Window", "open surfy", &apps), "nothing of the action was said");
    }

    #[test]
    fn opening_by_name_by_kind_or_not_at_all() {
        let apps = desktop_apps();
        assert_eq!(open_plan("webby", &apps).unwrap()[0]["target"], "webby");
        assert_eq!(open_plan("tube.test", &apps).unwrap()[0]["target"], "https://tube.test");
        assert!(open_plan("zqxw", &apps).unwrap_err().contains("zqxw"), "what wasn't found is told");
    }

    #[test]
    fn closing_by_name_by_kind_or_the_focused_window() {
        let apps = desktop_apps();
        let mut ours = window("termy", "MAVIS", 1, true);
        ours.pid = Some(4242);
        let open = [window("webby", "News", 2, false), ours.clone()];
        let spared: std::collections::HashSet<u32> = [4242].into_iter().collect();
        assert!(matches!(close_app(Some("Webby"), &open, &apps, &spared), Close::Windows { .. }));
        assert!(matches!(close_app(None, &open, &apps, &spared), Close::Mine(_)), "never MAVIS's own window");
        assert!(matches!(close_app(Some("nothing here"), &open, &apps, &spared), Close::NotOpen(_)));
        assert_eq!(fullscreen_plan(Some("webby"), &open, &apps).unwrap()[0]["type"], "fullscreen");
        assert_eq!(fullscreen_plan(None, &open, &apps).unwrap()[0]["window"], ours.id.unwrap());
    }

    #[test]
    fn a_fact_to_remember_must_be_what_was_said() {
        assert!(restates("aaa bbb ccc ddd", "xxx bbb ccc ddd"));
        assert!(!restates("aaa bbb ccc ddd", "xxx yyy zzz"));
    }
}