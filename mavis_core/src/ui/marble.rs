// mavis_core/src/ui/marble.rs
// The orb's look: a glass marble with nested shells of light inside,
// turning freely in every direction. Its size stays fixed; everything
// moves inside the glass, except a slight pulse with MAVIS's voice.

use std::f32::consts::PI;

use crate::ui::states::OrbState;

/// Radius of the glass, in pixels; the rest of the 80px is glow.
const RADIUS: f32 = 26.0;

#[derive(Clone, Copy)]
struct Rgb(f32, f32, f32);

impl Rgb {
    const fn from(c: [u8; 3]) -> Self {
        Rgb(c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0)
    }
    fn add(&mut self, c: Rgb, k: f32) {
        self.0 += c.0 * k;
        self.1 += c.1 * k;
        self.2 += c.2 * k;
    }
    fn mix(self, other: Rgb, k: f32) -> Rgb {
        Rgb(self.0 * (1.0 - k) + other.0 * k, self.1 * (1.0 - k) + other.1 * k, self.2 * (1.0 - k) + other.2 * k)
    }
    /// Part way round the colour wheel to `other`, the short way: blue
    /// and amber meet at green, blue and red at violet.
    fn blend(self, other: Rgb, k: f32) -> Rgb {
        let (h1, s1, v1) = self.hsv();
        let (h2, s2, v2) = other.hsv();
        let turn = ((h2 - h1 + 540.0) % 360.0) - 180.0;
        Rgb::from_hsv((h1 + turn * k + 360.0) % 360.0, s1 + (s2 - s1) * k, v1 + (v2 - v1) * k)
    }
    fn hsv(self) -> (f32, f32, f32) {
        let (r, g, b) = (self.0, self.1, self.2);
        let max = r.max(g).max(b);
        let span = max - r.min(g).min(b);
        let hue = if span == 0.0 {
            0.0
        } else if max == r {
            60.0 * (((g - b) / span).rem_euclid(6.0))
        } else if max == g {
            60.0 * ((b - r) / span + 2.0)
        } else {
            60.0 * ((r - g) / span + 4.0)
        };
        (hue, if max == 0.0 { 0.0 } else { span / max }, max)
    }
    fn from_hsv(h: f32, s: f32, v: f32) -> Rgb {
        let c = v * s;
        let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
        let (r, g, b) = match (h / 60.0) as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        Rgb(r + m, g + m, b + m)
    }
}

/// One palette part way to another, each of its colours.
fn blended(a: Colours, b: Colours, k: f32) -> Colours {
    (a.0.blend(b.0, k), a.1.blend(b.1, k), a.2.blend(b.2, k))
}

/// (centre, main, deep glass)
type Colours = (Rgb, Rgb, Rgb);
// The four the orb is known by: idle and listening, speaking, error. Every
// other state is made from them, so the orb reads as one palette.
const BLUE: Colours = (Rgb::from([160, 240, 255]), Rgb::from([20, 130, 255]), Rgb::from([4, 18, 55]));
const AMBER: Colours = (Rgb::from([255, 240, 170]), Rgb::from([255, 160, 20]), Rgb::from([58, 28, 0]));
const CRIMSON: Colours = (Rgb::from([255, 200, 210]), Rgb::from([255, 35, 75]), Rgb::from([58, 0, 12]));
const GREY: Rgb = Rgb::from([150, 160, 175]);

/// Thinking: between blue and red, violet.
fn thinking() -> Colours {
    blended(BLUE, CRIMSON, 0.45)
}

/// Working: between blue and amber, a sea green.
fn working() -> Colours {
    blended(BLUE, AMBER, 0.4)
}

/// Celebrating: amber warmed towards red.
fn celebrating() -> Colours {
    blended(AMBER, CRIMSON, 0.3)
}

/// Asleep: the blue, faded towards grey.
fn asleep() -> Colours {
    (BLUE.0.mix(GREY, 0.5), BLUE.1.mix(GREY, 0.6), BLUE.2.mix(GREY, 0.1))
}

struct Look {
    colours: Colours,
    /// How fast the marble turns and the dots run.
    speed: f32,
    /// Breathing, shown as light rather than size.
    breath_amp: f32,
    breath_speed: f32,
}

fn look(state: OrbState) -> Look {
    let (colours, speed, breath_amp, breath_speed) = match state {
        OrbState::Idle => (BLUE, 0.25, 0.02, 1.2),
        OrbState::Listening => (BLUE, 0.5, 0.03, 3.0),
        OrbState::Thinking => (thinking(), 0.9, 0.02, 2.0),
        // Speaking and asking are both MAVIS talking: one look.
        OrbState::Speaking | OrbState::Asking => (AMBER, 0.6, 0.03, 4.0),
        OrbState::Working => (working(), 0.8, 0.02, 2.5),
        OrbState::Error => (CRIMSON, 1.2, 0.05, 6.0),
        OrbState::Asleep => (asleep(), 0.08, 0.01, 0.7),
        OrbState::Celebrating => (celebrating(), 1.0, 0.05, 5.0),
    };
    Look { colours, speed, breath_amp, breath_speed }
}

/// Axes of the patterns fixed in the marble: one per shell, one per dotted ring.
const SHELL_AXES: [[f32; 3]; 5] = [[0.0, 0.0, 1.0], [1.0, 0.3, 0.2], [0.2, 1.0, 0.4], [0.6, -0.5, 0.7], [-0.4, 0.8, -0.3]];
const DOT_AXES: [[f32; 3]; 2] = [[0.1, 0.2, 1.0], [0.9, 0.1, -0.4]];
/// Dotted rings: (radius, dots, direction).
const DOT_RINGS: [(f32, f32, f32); 2] = [(0.5, 36.0, 1.0), (0.7, 48.0, -1.0)];
const SPOKES: usize = 46;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

type Mat = [[f32; 3]; 3];

fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

fn apply(m: &Mat, v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

fn normalise(v: [f32; 3]) -> [f32; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    v.map(|c| c / n)
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The marble's rotation: turning round x, y and z together at unrelated
/// speeds, so it never visibly repeats.
fn turn(t: f32, rate: f32) -> Mat {
    let (a, b, c) = (t * rate * 0.9, t * rate * 0.61, t * rate * 0.37);
    let rx = [[1.0, 0.0, 0.0], [0.0, a.cos(), -a.sin()], [0.0, a.sin(), a.cos()]];
    let ry = [[b.cos(), 0.0, b.sin()], [0.0, 1.0, 0.0], [-b.sin(), 0.0, b.cos()]];
    let rz = [[c.cos(), -c.sin(), 0.0], [c.sin(), c.cos(), 0.0], [0.0, 0.0, 1.0]];
    mul(&rz, &mul(&ry, &rx))
}

/// Two screen-space directions for measuring angle round a marble-fixed
/// axis at a point on a shell's outline.
fn basis(m: &Mat, axis: [f32; 3]) -> ([f32; 2], [f32; 2]) {
    let axis = normalise(axis);
    let up = if axis[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let e1 = normalise(cross(axis, up));
    let e2 = cross(axis, e1);
    let (s1, s2) = (apply(m, e1), apply(m, e2));
    ([s1[0], s1[1]], [s2[0], s2[1]])
}

/// Directions spread evenly over a sphere, for the spokes.
fn spoke(i: usize) -> [f32; 3] {
    let golden = PI * (3.0 - 5f32.sqrt());
    let z = 1.0 - 2.0 * (i as f32 + 0.5) / SPOKES as f32;
    let r = (1.0 - z * z).sqrt();
    let th = golden * i as f32;
    [r * th.cos(), r * th.sin(), z]
}

/// Draw the orb. `level` is 0–1: MAVIS's voice while it talks, the
/// microphone otherwise. Pixels are 0xAARRGGBB, straight alpha.
pub fn render(buffer: &mut [u32], size: usize, t: f32, state: OrbState, level: f32) {
    let look = look(state);
    let (centre, main, deep) = look.colours;
    let level = level.clamp(0.0, 1.0);
    let talking = matches!(state, OrbState::Speaking | OrbState::Asking);
    let asleep = state == OrbState::Asleep;

    // A slight pulse with the voice, like a mouth; otherwise a fixed size.
    let radius = if talking { RADIUS * (1.0 + 0.1 * level) } else { RADIUS };
    let breath = look.breath_amp * (t * look.breath_speed).sin();
    let lit = if asleep { 0.35 } else { 1.0 } * (1.0 + breath * 5.0);

    let m = turn(t, 0.2 + look.speed * 0.6);
    let shells: Vec<_> = SHELL_AXES.iter().map(|a| basis(&m, *a)).collect();
    let dots: Vec<_> = DOT_AXES.iter().map(|a| basis(&m, *a)).collect();
    // Spokes fixed in the marble, as seen now: direction and length.
    let spokes: Vec<(f32, f32, f32)> = (0..SPOKES)
        .filter_map(|i| {
            let s = apply(&m, spoke(i));
            let len = s[0].hypot(s[1]);
            (len >= 0.05).then(|| (s[0] / len, s[1] / len, len))
        })
        .collect();
    let rim_light = main.mix(centre, 0.4);
    let dot_light = centre.mix(main, 0.3);
    let half = size as f32 / 2.0;

    for (i, p) in buffer.iter_mut().enumerate() {
        let dx = (i % size) as f32 + 0.5 - half;
        let dy = (i / size) as f32 + 0.5 - half;
        let dist = dx.hypot(dy);
        let r = dist / radius;
        let ang = dy.atan2(dx);
        let (ca, sa) = (ang.cos(), ang.sin());
        let around = |b: &([f32; 2], [f32; 2])| (ca * b.1[0] + sa * b.1[1]).atan2(ca * b.0[0] + sa * b.0[1]);

        let body = smoothstep(1.0, 0.97, r);
        let glow = (-(dist - radius).max(0.0).powi(2) / 45.0).exp() * 0.5 * (1.0 - body) * if asleep { 0.35 } else { 1.0 };
        let alpha = body + glow;
        if alpha < 0.004 {
            *p = 0;
            continue;
        }

        let mut col = deep;
        if body > 0.0 {
            col.add(main, 0.12 + 0.55 * smoothstep(0.55, 1.0, r));

            // U's rings are nested glass shells: always round, with
            // breaks that slide and swap as the marble turns.
            let band = r * 7.0;
            let idx = band.floor();
            if (2.0..7.0).contains(&idx) {
                let line = smoothstep(0.22, 0.0, (band - idx - 0.5).abs());
                let shell = idx as usize;
                let seg = ((around(&shells[shell % shells.len()]) * (3.0 + idx) + idx * 1.7).sin() > 0.1) as u8 as f32;
                let circuits = line * seg * smoothstep(0.3, 0.45, r) * smoothstep(1.0, 0.9, r);
                let mut pulse = 0.0;
                if state == OrbState::Thinking {
                    // Light running outward along the circuits.
                    pulse = smoothstep(0.12, 0.0, ((r - t * 0.6).rem_euclid(0.5) - 0.25).abs()) * 1.2;
                }
                if talking {
                    // Like a level meter: louder lights the arcs further out.
                    let reach = 0.3 + 0.75 * level;
                    pulse += smoothstep(reach + 0.08, reach - 0.08, r) * level * 1.6;
                }
                col.add(main, circuits * (0.5 + pulse) * lit);
            }

            // Light filling the glass from the centre.
            col.add(main, (-(r / 0.6).powi(2)).exp() * 0.45 * lit);

            // Spokes like cracks, swinging round and shortening as it turns.
            if (0.15..1.0).contains(&r) {
                let mut streak = 0.0f32;
                for &(ux, uy, len) in &spokes {
                    let along = (dx * ux + dy * uy) / radius;
                    if along <= 0.0 || along > len {
                        continue;
                    }
                    let off = (-dx * uy + dy * ux).abs() / radius;
                    streak = streak.max(smoothstep(0.025, 0.0, off) * smoothstep(len, len * 0.6, along));
                }
                streak *= smoothstep(0.15, 0.5, r) * smoothstep(1.0, 0.75, r);
                col.add(rim_light, streak * 0.5 * lit);
            }

            // Two dotted rings running opposite ways; they flash with the voice.
            for (k, &(rr, n, dir)) in DOT_RINGS.iter().enumerate() {
                let near = smoothstep(0.035, 0.0, (r - rr).abs());
                if near > 0.0 {
                    let on = ((around(&dots[k]) / (2.0 * PI) * n + t * look.speed * dir * 2.0).rem_euclid(1.0) < 0.45) as u8 as f32;
                    col.add(dot_light, near * on * (0.55 + 0.6 * level) * lit);
                }
            }

            // Bright centre with rays; grows with the voice.
            let size_c = 0.13 * (1.0 + level * 0.6);
            let core = (-(r / size_c).powi(2)).exp();
            let rays = (0.5 + 0.5 * (ang * 11.0 + t * 0.7).sin()).powi(6) + (0.5 + 0.5 * (ang * 7.0 - t * 0.5).sin()).powi(8);
            let rays = rays * (-r * 4.5).exp() * (0.7 + level);
            col.add(main, ((-(r / (size_c * 2.6)).powi(2)).exp() * 0.9 + rays * 0.7) * lit);
            col.add(centre, core * 1.3 * lit);
            col.add(Rgb(1.0, 1.0, 1.0), core * 0.6 * lit);

            // Glass rim and a highlight that stays put.
            let rim = smoothstep(0.9, 0.99, r) * smoothstep(1.02, 0.98, r);
            col.add(rim_light, rim * 0.9 * (0.6 + 0.4 * lit));
            let hl = smoothstep(0.82, 0.95, r) * smoothstep(1.0, 0.94, r) * (ang + 2.3).cos().max(0.0).powi(2);
            col.add(Rgb(1.0, 1.0, 1.0), hl * 0.5);
            if state == OrbState::Working {
                let sweep = (ang - t * 3.0).cos().max(0.0).powi(12) * smoothstep(0.85, 0.97, r) * smoothstep(1.02, 0.97, r);
                col.add(centre, sweep * 1.4);
            }
        }

        // Glass over its glow, then back to straight colour.
        let mut out = Rgb(col.0 * body, col.1 * body, col.2 * body);
        out.add(main, glow);
        out = Rgb(out.0 / alpha, out.1 / alpha, out.2 / alpha);
        if state == OrbState::Listening {
            // A ring spreading from the centre to the rim, inside the glass.
            let phase = (t * 1.2).rem_euclid(1.0);
            let ring = smoothstep(0.05, 0.0, (r - (0.2 + phase * 0.75)).abs()) * (1.0 - phase) * 0.8 * body;
            out.add(main.mix(centre, 0.5), ring);
        }

        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0) as u32;
        *p = (byte(alpha) << 24) | (byte(out.0) << 16) | (byte(out.1) << 8) | byte(out.2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: usize = 80;

    fn draw(state: OrbState, t: f32, level: f32) -> Vec<u32> {
        let mut buf = vec![0; SIZE * SIZE];
        render(&mut buf, SIZE, t, state, level);
        buf
    }

    /// Solid pixels across the middle row: the glass's width.
    fn width(buf: &[u32]) -> usize {
        buf[SIZE * SIZE / 2..SIZE * SIZE / 2 + SIZE].iter().filter(|p| *p >> 24 > 200).count()
    }

    #[test]
    fn the_orb_keeps_its_size_while_it_animates() {
        for state in [OrbState::Idle, OrbState::Listening, OrbState::Thinking, OrbState::Working, OrbState::Error] {
            let widths: Vec<_> = (0..40).map(|f| width(&draw(state, f as f32 * 0.3, 0.8))).collect();
            assert!(widths.iter().all(|w| *w == widths[0]), "{:?} changed size: {:?}", state, widths);
        }
    }

    #[test]
    fn it_pulses_with_mavis_voice_when_talking() {
        let quiet = width(&draw(OrbState::Speaking, 1.0, 0.0));
        let loud = width(&draw(OrbState::Speaking, 1.0, 1.0));
        assert!(loud > quiet, "quiet {} loud {}", quiet, loud);
        assert_eq!(draw(OrbState::Speaking, 1.0, 0.6), draw(OrbState::Asking, 1.0, 0.6));
    }

    /// Each state still looks different from the others.
    #[test]
    fn every_state_has_its_own_look() {
        let states = [OrbState::Idle, OrbState::Thinking, OrbState::Speaking, OrbState::Working, OrbState::Error, OrbState::Asleep, OrbState::Celebrating];
        let looks: Vec<Vec<u32>> = states.iter().map(|s| draw(*s, 1.0, 0.0)).collect();
        for i in 0..looks.len() {
            for j in i + 1..looks.len() {
                assert_ne!(looks[i], looks[j], "{:?} looks like {:?}", states[i], states[j]);
            }
        }
    }

    #[test]
    fn the_inside_moves_between_frames() {
        assert_ne!(draw(OrbState::Idle, 1.0, 0.0), draw(OrbState::Idle, 1.5, 0.0));
    }

    #[test]
    fn the_corners_stay_clear() {
        let buf = draw(OrbState::Error, 2.0, 1.0);
        assert_eq!(buf[0], 0);
        assert_eq!(buf[SIZE * SIZE - 1], 0);
    }
}