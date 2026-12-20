// mavis_core/src/ui/bubble.rs
// The question bubble beside the orb: a chat bubble whose tail points at
// the orb, with the user's own words, what MAVIS would do word for word, and
// two buttons. Sized from the orb; the list scrolls instead of growing.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// What a risky question shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    /// "Move to the Trash?"
    pub title: String,
    /// What the user said, as they said it.
    pub said: String,
    /// The files with their sizes, or the command's lines.
    pub items: Vec<(String, String)>,
    /// Why it's asked, in one or two lines.
    pub note: String,
    pub yes: String,
    pub no: String,
    /// Which question this is: a click answers only it.
    pub id: String,
}

impl Question {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "title": self.title, "said": self.said, "note": self.note, "yes": self.yes, "no": self.no, "id": self.id,
            "items": self.items.iter().map(|(a, b)| serde_json::json!([a, b])).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let text = |k: &str| v[k].as_str().map(String::from);
        let items = v["items"]
            .as_array()?
            .iter()
            .map(|i| (i[0].as_str().unwrap_or("").to_string(), i[1].as_str().unwrap_or("").to_string()))
            .collect();
        Some(Self { title: text("title")?, said: text("said")?, items, note: text("note")?, yes: text("yes")?, no: text("no")?, id: text("id").unwrap_or_default() })
    }
}

/// Whether the bubble is up and can take a click, shared with the gate.
/// Without it (no font, no overlay), risky questions are answered aloud.
pub fn ready_flag() -> Arc<AtomicBool> {
    static READY: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    READY.get_or_init(Arc::default).clone()
}

pub fn ready() -> bool {
    ready_flag().load(Ordering::Relaxed)
}

/// The system's sans-serif font, found once with fontconfig.
pub fn font() -> Option<&'static fontdue::Font> {
    static FONT: OnceLock<Option<fontdue::Font>> = OnceLock::new();
    FONT.get_or_init(|| {
        let file = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", "sans-serif"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|f| !f.is_empty());
        let fallbacks = ["/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/noto/NotoSans-Regular.ttf"];
        let bytes = file.into_iter().chain(fallbacks.iter().map(|s| s.to_string())).find_map(|f| std::fs::read(f).ok())?;
        match fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()) {
            Ok(font) => Some(font),
            Err(e) => {
                log::warn!("Bubble: the system font couldn't be read: {}", e);
                None
            }
        }
    })
    .as_ref()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Everything measured from the orb's size.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub width: i32,
    pub px: f32,
    pub line: i32,
    pub pad: i32,
    /// Lines of the list shown before it scrolls.
    pub list_lines: i32,
    /// How far the tail reaches out, and its corner rounding.
    pub tail: i32,
    pub radius: i32,
}

pub fn metrics(orb: usize) -> Metrics {
    let orb = orb as f32;
    let px = (orb * 0.15).max(9.0);
    Metrics {
        width: (orb * 3.5).round() as i32,
        px,
        line: (px * 1.4).round() as i32,
        pad: (orb * 0.1).round().max(4.0) as i32,
        list_lines: 4,
        tail: (orb * 0.16).round().max(5.0) as i32,
        radius: (orb * 0.16).round().max(6.0) as i32,
    }
}

const BG: u32 = 0xF21C1C21;
const EDGE: u32 = 0xFF3A3A44;
const TEXT: u32 = 0xFFECECEF;
const DIM: u32 = 0xFF9C9CA6;
const ACCENT: u32 = 0xFF7F77DD;

/// A question laid out at one orb size, with its scroll position.
pub struct Bubble {
    pub question: Question,
    m: Metrics,
    /// The list, one entry per drawn line: text, detail.
    lines: Vec<(String, String)>,
    note: Vec<String>,
    said: String,
    scroll: i32,
    pub height: i32,
    list: Rect,
    yes: Rect,
    no: Rect,
    glyphs: HashMap<char, (fontdue::Metrics, Vec<u8>)>,
    /// The tail's side (true: left, pointing left) and height of its tip.
    tail_left: bool,
    tail_y: i32,
}

impl Bubble {
    /// Lay `question` out; `measure` gives a string's width in pixels.
    pub fn new(question: Question, orb: usize, font: Option<&fontdue::Font>) -> Self {
        let m = metrics(orb);
        let measure = |s: &str| width(font, m.px, s);
        let inner = m.width - 2 * m.pad;
        let mut lines = Vec::new();
        for (text, detail) in &question.items {
            if detail.is_empty() {
                // A command: wrapped, so all of it can be read.
                lines.extend(wrap(text, inner, &measure).into_iter().map(|l| (l, String::new())));
            } else {
                let room = inner - measure(detail) - m.pad;
                lines.push((shorten_start(text, room, &measure), detail.clone()));
            }
        }
        let mut note = wrap(&question.note, inner, &measure);
        if note.len() > 2 {
            note.truncate(2);
            note[1] = shorten_end(&format!("{}…", note[1]), inner, &measure);
        }
        let said = shorten_end(&format!("You said: \u{201c}{}\u{201d}", question.said), inner, &measure);

        let shown = (lines.len() as i32).clamp(1, m.list_lines);
        let mut y = m.pad + m.line; // title
        if !question.said.is_empty() {
            y += m.line;
        }
        y += m.pad / 2;
        let list = Rect { x: m.pad, y, w: inner, h: shown * m.line };
        y += list.h + m.pad / 2 + note.len() as i32 * m.line + m.pad / 2;
        let button_h = m.line + m.pad / 2;
        let button_w = |label: &str| measure(label) + 2 * m.pad;
        let yes = Rect { x: m.width - m.pad - button_w(&question.yes), y, w: button_w(&question.yes), h: button_h };
        let no = Rect { x: yes.x - m.pad / 2 - button_w(&question.no), y, w: button_w(&question.no), h: button_h };
        let height = y + button_h + m.pad;
        let tail_y = (orb as i32 / 2).min(height / 2);
        Self { question, m, lines, note, said, scroll: 0, height, list, yes, no, glyphs: HashMap::new(), tail_left: false, tail_y }
    }

    /// The whole surface: the bubble and its tail.
    pub fn width(&self) -> i32 {
        self.m.width + self.m.tail
    }

    /// Point the tail at the orb: from the left or right side, `y` from the
    /// top. True when that changed what's drawn.
    pub fn point_at(&mut self, left: bool, y: i32) -> bool {
        let edge = self.m.radius + self.m.tail;
        let y = y.clamp(edge, (self.height - edge).max(edge));
        let changed = (left, y) != (self.tail_left, self.tail_y);
        (self.tail_left, self.tail_y) = (left, y);
        changed
    }

    /// Where the bubble's body starts, past a tail on the left.
    fn body_x(&self) -> i32 {
        if self.tail_left { self.m.tail } else { 0 }
    }

    /// Scroll the list by `dy` pixels, kept within it.
    pub fn scroll_by(&mut self, dy: f64) -> bool {
        let most = (self.lines.len() as i32 * self.m.line - self.list.h).max(0);
        let to = (self.scroll + dy.round() as i32).clamp(0, most);
        let moved = to != self.scroll;
        self.scroll = to;
        moved
    }

    /// Some(true) for the yes button, Some(false) for the other.
    pub fn hit(&self, x: f64, y: f64) -> Option<bool> {
        let (x, y) = (x as i32 - self.body_x(), y as i32);
        if self.yes.contains(x, y) {
            Some(true)
        } else if self.no.contains(x, y) {
            Some(false)
        } else {
            None
        }
    }

    /// Draw into `buf` (straight-alpha 0xAARRGGBB, width × height).
    pub fn render(&mut self, buf: &mut [u32], font: Option<&fontdue::Font>) {
        let full = self.width();
        let mut body = vec![0u32; (self.m.width * self.height) as usize];
        self.render_body(&mut body, font);
        buf.fill(0);
        let x0 = self.body_x();
        for (row, line) in body.chunks_exact(self.m.width as usize).enumerate() {
            let start = row * full as usize + x0 as usize;
            buf[start..start + line.len()].copy_from_slice(line);
        }
        // The tail, over the body's edge so no seam shows where it joins.
        let (m, y) = (self.m, self.tail_y);
        let (base, dir) = if self.tail_left { (m.tail, -1) } else { (m.width - 1, 1) };
        fill_tail(buf, full, base, dir, y, m.pad, m.tail + 1, EDGE);
        fill_tail(buf, full, base - dir * 2, dir, y, m.pad - 1, m.tail + 1, BG);
    }

    fn render_body(&mut self, buf: &mut [u32], font: Option<&fontdue::Font>) {
        let (w, h, m) = (self.m.width, self.height, self.m);
        let r = m.radius;
        fill_round(buf, w, Rect { x: 0, y: 0, w, h }, r, EDGE);
        fill_round(buf, w, Rect { x: 1, y: 1, w: w - 2, h: h - 2 }, r - 1, BG);
        let Some(font) = font else { return };
        let baseline = |top: i32| top + (m.line as f32 * 0.72) as i32;
        let mut y = m.pad;
        let title = self.question.title.clone();
        self.text(buf, font, &title, m.pad, baseline(y), TEXT, None);
        y += m.line;
        if !self.question.said.is_empty() {
            let said = self.said.clone();
            self.text(buf, font, &said, m.pad, baseline(y), DIM, None);
        }

        // The list, clipped to its box and scrolled.
        let list = self.list;
        let lines = self.lines.clone();
        for (i, (text, detail)) in lines.iter().enumerate() {
            let top = list.y + i as i32 * m.line - self.scroll;
            if top + m.line <= list.y || top >= list.y + list.h {
                continue;
            }
            self.text(buf, font, text, list.x, baseline(top), TEXT, Some(list));
            if !detail.is_empty() {
                let dx = list.x + list.w - width(Some(font), m.px, detail);
                self.text(buf, font, detail, dx, baseline(top), DIM, Some(list));
            }
        }
        let content = lines.len() as i32 * m.line;
        if content > list.h {
            let bar_h = (list.h * list.h / content).max(m.pad);
            let bar_y = list.y + (list.h - bar_h) * self.scroll / (content - list.h);
            fill_round(buf, w, Rect { x: w - m.pad / 2 - 2, y: bar_y, w: 3, h: bar_h }, 1, DIM);
        }

        let mut y = list.y + list.h + m.pad / 2;
        for line in self.note.clone() {
            self.text(buf, font, &line, m.pad, baseline(y), DIM, None);
            y += m.line;
        }

        let (yes, no) = (self.yes, self.no);
        fill_round(buf, w, yes, m.pad / 2, ACCENT);
        fill_round(buf, w, no, m.pad / 2, EDGE);
        let (yes_label, no_label) = (self.question.yes.clone(), self.question.no.clone());
        let centre = |r: Rect| r.y + (r.h as f32 * 0.68) as i32;
        self.text(buf, font, &yes_label, yes.x + m.pad, centre(yes), TEXT, None);
        self.text(buf, font, &no_label, no.x + m.pad, centre(no), TEXT, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, buf: &mut [u32], font: &fontdue::Font, s: &str, x: i32, baseline: i32, colour: u32, clip: Option<Rect>) {
        let (w, h, px) = (self.m.width, self.height, self.m.px);
        let clip = clip.unwrap_or(Rect { x: 0, y: 0, w, h });
        let mut pen = x as f32;
        for c in s.chars() {
            let (gm, bitmap) = self.glyphs.entry(c).or_insert_with(|| font.rasterize(c, px));
            let gx = pen.round() as i32 + gm.xmin;
            let gy = baseline - gm.height as i32 - gm.ymin;
            for row in 0..gm.height as i32 {
                for col in 0..gm.width as i32 {
                    let (px_x, px_y) = (gx + col, gy + row);
                    if !clip.contains(px_x, px_y) {
                        continue;
                    }
                    let a = bitmap[(row * gm.width as i32 + col) as usize];
                    if a > 0 {
                        blend(&mut buf[(px_y * w + px_x) as usize], colour, a);
                    }
                }
            }
            pen += gm.advance_width;
        }
    }
}

/// A string's width in pixels at `px`; a rough guess without a font.
fn width(font: Option<&fontdue::Font>, px: f32, s: &str) -> i32 {
    match font {
        Some(font) => s.chars().map(|c| font.metrics(c, px).advance_width).sum::<f32>().ceil() as i32,
        None => (s.chars().count() as f32 * px * 0.55).ceil() as i32,
    }
}

/// Wrapped to `room` pixels, at spaces where it can, anywhere where it can't.
fn wrap(s: &str, room: i32, measure: &impl Fn(&str) -> i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in s.split(' ') {
        let candidate = if line.is_empty() { word.to_string() } else { format!("{} {}", line, word) };
        if measure(&candidate) <= room {
            line = candidate;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        // A word longer than the line is broken where it runs out.
        let mut rest = word.to_string();
        while measure(&rest) > room {
            let mut cut = rest.chars().count();
            while cut > 1 && measure(&rest.chars().take(cut).collect::<String>()) > room {
                cut -= 1;
            }
            lines.push(rest.chars().take(cut).collect());
            rest = rest.chars().skip(cut).collect();
        }
        line = rest;
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// Cut from the start, keeping the end: for a path, the name is what counts.
fn shorten_start(s: &str, room: i32, measure: &impl Fn(&str) -> i32) -> String {
    if measure(s) <= room {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    (1..chars.len())
        .map(|skip| format!("…{}", chars[skip..].iter().collect::<String>()))
        .find(|t| measure(t) <= room)
        .unwrap_or_else(|| "…".into())
}

/// Cut from the end.
fn shorten_end(s: &str, room: i32, measure: &impl Fn(&str) -> i32) -> String {
    if measure(s) <= room {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    (1..chars.len())
        .rev()
        .map(|keep| format!("{}…", chars[..keep].iter().collect::<String>().trim_end()))
        .find(|t| measure(t) <= room)
        .unwrap_or_else(|| "…".into())
}

/// `colour` over `dst` at coverage `a` (0–255).
fn blend(dst: &mut u32, colour: u32, a: u8) {
    let a = a as u32 * (colour >> 24) / 255;
    let mix = |shift: u32| {
        let (s, d) = ((colour >> shift) & 0xff, (*dst >> shift) & 0xff);
        (s * a + d * (255 - a)) / 255
    };
    let alpha = (*dst >> 24).max(a);
    *dst = (alpha << 24) | (mix(16) << 16) | (mix(8) << 8) | mix(0);
}

/// The bubble's tail: a wedge from `base` going `dir` (±1) for `length`,
/// `half` high either side of `y` at the base, narrowing to the tip.
#[allow(clippy::too_many_arguments)]
fn fill_tail(buf: &mut [u32], stride: i32, base: i32, dir: i32, y: i32, half: i32, length: i32, colour: u32) {
    let rows = buf.len() as i32 / stride;
    for dy in -half..=half {
        let row = y + dy;
        if row < 0 || row >= rows {
            continue;
        }
        let reach = length as f32 * (1.0 - dy.abs() as f32 / (half as f32 + 1.0));
        for i in 0..reach.ceil() as i32 {
            let x = base + dir * i;
            if x < 0 || x >= stride {
                continue;
            }
            let cover = (reach - i as f32).clamp(0.0, 1.0);
            blend(&mut buf[(row * stride + x) as usize], colour, (cover * 255.0) as u8);
        }
    }
}

/// A filled rectangle with rounded corners, edges softened.
fn fill_round(buf: &mut [u32], stride: i32, r: Rect, radius: i32, colour: u32) {
    let rows = buf.len() as i32 / stride;
    let radius = radius.max(0) as f32;
    for y in r.y.max(0)..(r.y + r.h).min(rows) {
        for x in r.x.max(0)..(r.x + r.w).min(stride) {
            // Distance outside the rounded corner, if in one.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cx = fx.clamp(r.x as f32 + radius, (r.x + r.w) as f32 - radius);
            let cy = fy.clamp(r.y as f32 + radius, (r.y + r.h) as f32 - radius);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt() - radius;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover > 0.0 {
                let p = &mut buf[(y * stride + x) as usize];
                if cover >= 1.0 && colour >> 24 == 0xff {
                    *p = colour;
                } else {
                    blend(p, colour, (cover * 255.0) as u8);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(items: usize) -> Question {
        Question {
            title: "Move to the Trash?".into(),
            said: "clear out my old logs".into(),
            items: (0..items).map(|i| (format!("~/logs/2026-{:02}.log", i + 1), "4 KB".into())).collect(),
            note: "Holds 7 files, 31 KB, and can be put back from the Trash.".into(),
            yes: "Move to Trash".into(),
            no: "Keep".into(),
            id: "alpha".into(),
        }
    }

    /// A small orb gets a small bubble: everything is measured from it.
    #[test]
    fn the_bubble_follows_the_orb_size() {
        let at_80 = Bubble::new(question(2), 80, None);
        let at_40 = Bubble::new(question(2), 40, None);
        assert_eq!(at_80.width(), 280 + 13, "the bubble and its tail");
        assert_eq!(at_40.width(), 140 + 6);
        assert!(at_80.height <= 80 * 5 / 2, "compact: {}", at_80.height);
        assert!(at_40.height < at_80.height);
    }

    /// A long list scrolls inside a box of four lines; the bubble doesn't grow.
    #[test]
    fn a_long_list_scrolls_instead_of_growing() {
        let mut short = Bubble::new(question(4), 80, None);
        let mut long = Bubble::new(question(40), 80, None);
        assert_eq!(short.height, long.height);
        assert!(!short.scroll_by(50.0), "nothing to scroll");
        assert!(long.scroll_by(50.0));
        long.scroll_by(1e6);
        assert_eq!(long.scroll, 40 * long.m.line - long.list.h, "stops at the end");
        long.scroll_by(-1e6);
        assert_eq!(long.scroll, 0);
    }

    /// The buttons answer wherever the tail is.
    #[test]
    fn the_buttons_answer() {
        let mut b = Bubble::new(question(1), 80, None);
        for left in [false, true] {
            b.point_at(left, 40);
            let shift = if left { b.m.tail as f64 } else { 0.0 };
            let centre = |r: Rect| ((r.x + r.w / 2) as f64 + shift, (r.y + r.h / 2) as f64);
            assert_eq!(b.hit(centre(b.yes).0, centre(b.yes).1), Some(true));
            assert_eq!(b.hit(centre(b.no).0, centre(b.no).1), Some(false));
            assert_eq!(b.hit(2.0, 2.0), None);
        }
        assert!(b.no.x + b.no.w <= b.yes.x && b.yes.x + b.yes.w <= b.width());
    }

    /// The tail points at the orb, kept clear of the rounded corners.
    #[test]
    fn the_tail_points_at_the_orb() {
        let mut b = Bubble::new(question(3), 80, None);
        assert!(b.point_at(true, 40));
        assert!(!b.point_at(true, 40), "nothing changed");
        b.point_at(false, -50);
        assert_eq!(b.tail_y, b.m.radius + b.m.tail);
        let mut buf = vec![0u32; (b.width() * b.height) as usize];
        b.render(&mut buf, None);
        let tip = (b.tail_y * b.width() + b.width() - 2) as usize;
        assert!(buf[tip] >> 24 > 0, "the tail reaches out on the right");
        assert_eq!(buf[(2 * b.width() + b.width() - 2) as usize] >> 24, 0, "only the tail reaches out");
    }

    /// A path too long for its line keeps its end; a command is wrapped whole.
    #[test]
    fn long_text_keeps_what_matters() {
        let measure = |s: &str| s.chars().count() as i32;
        assert_eq!(shorten_start("~/Projects/alpha/target/debug/build.log", 12, &measure), "…g/build.log");
        assert_eq!(shorten_end("You said: clear the logs", 12, &measure), "You said: c…");
        let wrapped = wrap("git -C ~/Projects/alpha push origin main", 16, &measure);
        assert_eq!(wrapped.concat().replace(' ', ""), "git -C ~/Projects/alpha push origin main".replace(' ', ""));
        assert!(wrapped.iter().all(|l| measure(l) <= 16), "{:?}", wrapped);
    }

    #[test]
    fn it_draws_with_the_system_font() {
        let font = font();
        let mut b = Bubble::new(question(9), 80, font);
        let mut buf = vec![0u32; (b.width() * b.height) as usize];
        b.render(&mut buf, font);
        assert_eq!(buf[(b.height / 2 * b.width() + 3) as usize] >> 24, 0xff, "filled");
        assert_eq!(buf[0] >> 24, 0, "rounded corner");
        if font.is_some() {
            assert!(buf.iter().any(|&p| p & 0xffffff == TEXT & 0xffffff), "text drawn");
        }
    }

    #[test]
    fn a_question_travels_as_json() {
        let q = question(3);
        assert_eq!(Question::from_json(&q.to_json()), Some(q));
    }
}