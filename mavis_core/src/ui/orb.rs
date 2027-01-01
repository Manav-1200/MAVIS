// mavis_core/src/ui/orb.rs
// Living Orb UI. Small (80×80), borderless, transparent, draggable.
// The look is drawn in marble.rs; it follows the microphone while
// listening and MAVIS's own voice while it talks.
//
// On Wayland compositors with the layer shell (niri, Alphawm, Sway, KDE…)
// the orb is an overlay: above every window, on every workspace, never
// focused. Elsewhere (GNOME, X11) it's a borderless window.
// Risky questions open a bubble beside the overlay (bubble.rs).

use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::ui::bubble::Question;
use crate::ui::states::OrbState;

const ORB_SIZE: usize = 80;
const BUFFER_LEN: usize = ORB_SIZE * ORB_SIZE;

/// A press shorter than this that barely moves is a tap, not a drag.
const TAP_MAX_HOLD: Duration = Duration::from_millis(400);
const TAP_MAX_TRAVEL: f32 = 4.0;

/// How loud MAVIS's voice is right now (0–1), as f32 bits. Set by
/// playback, read by the orb each frame; one MAVIS, one orb.
static VOICE_LEVEL: AtomicU32 = AtomicU32::new(0);

pub fn set_voice_level(level: f32) {
    VOICE_LEVEL.store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

fn voice_level() -> f32 {
    f32::from_bits(VOICE_LEVEL.load(Ordering::Relaxed))
}

/// Rises at once, falls away smoothly, like an audio meter: by 0.92 every
/// 60th of a second, whatever the frame rate.
fn follow(current: f32, input: f32, dt: f32) -> f32 {
    input.max(current * fade(dt))
}

fn fade(dt: f32) -> f32 {
    0.92f32.powf(dt * 60.0)
}

/// How long between frames. The marble turns slowly, so 30 a second looks
/// the same as the screen's 120–144 and costs a quarter; asleep, 10. While
/// it's being dragged, it follows the pointer at full speed.
fn frame_interval(state: OrbState, dragging: bool) -> Duration {
    match (dragging, state) {
        (true, _) => Duration::ZERO,
        (false, OrbState::Asleep) => Duration::from_millis(100),
        (false, _) => Duration::from_millis(33),
    }
}

/// What the orb reacts to: MAVIS's voice while it talks, the microphone
/// (RMS, typically 0–0.05) while listening, and nothing otherwise, so a
/// noisy room doesn't stir it.
fn level(state: OrbState, mic: f32, voice: f32) -> f32 {
    match state {
        OrbState::Speaking | OrbState::Asking => voice,
        OrbState::Listening => (mic * 20.0).min(1.0),
        _ => 0.0,
    }
}

/// The orb hiding itself after a while with nothing happening (`[orb]
/// hide_after`, in seconds; unset or 0, never). MAVIS talking, asking or
/// working brings it back, and so does a request it took up (thinking for
/// a moment); sound it only listened to doesn't.
struct AutoHide {
    after: Option<Duration>,
    thinking_since: Option<Instant>,
    last_busy: Instant,
    shown: f32,
}

/// Thinking this long is a request being answered, not a sound let go.
const THINKING_SHOWS: Duration = Duration::from_millis(700);
/// How long the orb takes to fade in or out.
const FADE_SECS: f32 = 0.5;

impl AutoHide {
    fn new(after: Option<String>, now: Instant) -> Self {
        let after = after.and_then(|v| v.trim().parse::<f32>().ok()).filter(|s| *s > 0.0).map(Duration::from_secs_f32);
        Self { after, thinking_since: None, last_busy: now, shown: 1.0 }
    }

    /// How much of the orb shows now, 0–1.
    fn step(&mut self, state: OrbState, now: Instant, dt: f32) -> f32 {
        let Some(after) = self.after else {
            return 1.0;
        };
        if state != OrbState::Thinking {
            self.thinking_since = None;
        }
        let busy = match state {
            OrbState::Speaking | OrbState::Asking | OrbState::Working | OrbState::Error | OrbState::Celebrating => true,
            OrbState::Thinking => now.duration_since(*self.thinking_since.get_or_insert(now)) >= THINKING_SHOWS,
            _ => false,
        };
        if busy {
            self.last_busy = now;
        }
        let step = dt / FADE_SECS;
        self.shown = if now.duration_since(self.last_busy) < after {
            (self.shown + step).min(1.0)
        } else {
            (self.shown - step).max(0.0)
        };
        self.shown
    }
}

/// A pixel with `shown` of its alpha (straight, not premultiplied).
fn faded(p: u32, shown: f32) -> u32 {
    if shown >= 1.0 {
        return p;
    }
    let alpha = ((p >> 24) as f32 * shown.max(0.0)).round() as u32;
    (alpha << 24) | (p & 0x00ff_ffff)
}

/// Hidden, the orb is drawn rarely: nothing shows.
const HIDDEN_FRAME: Duration = Duration::from_millis(250);

fn is_tap(held: Duration, travel: f32) -> bool {
    held <= TAP_MAX_HOLD && travel < TAP_MAX_TRAVEL
}

#[derive(Clone)]
pub struct Orb {
    state_tx: Sender<OrbState>,
    shutdown_tx: Sender<()>,
    energy_tx: Sender<f32>,
    question_tx: Sender<Option<Question>>,
}

impl Orb {
    /// `on_tap` runs (on the orb's thread) when the orb is clicked
    /// without being dragged; `on_answer` when a bubble button is.
    pub fn new(on_tap: impl Fn() + Send + 'static, on_answer: impl Fn(bool, String) + Send + 'static) -> Self {
        let (state_tx, state_rx) = channel::<OrbState>();
        let (shutdown_tx, shutdown_rx) = channel::<()>();
        let (energy_tx, energy_rx) = channel::<f32>();
        let (question_tx, question_rx) = channel::<Option<Question>>();

        // MAVIS_ORB=off runs headless. Useful on compositors where the orb
        // can't be placed sensibly — MAVIS still listens, thinks and speaks,
        // it just has no visible indicator.
        if matches!(std::env::var("MAVIS_ORB").as_deref(), Ok("off") | Ok("0")) {
            log::info!("Orb: disabled via MAVIS_ORB=off");
            // Drain the channels so senders never block on a full queue.
            thread::spawn(move || {
                loop {
                    let _ = state_rx.recv_timeout(Duration::from_secs(1));
                    while energy_rx.try_recv().is_ok() {}
                    while question_rx.try_recv().is_ok() {}
                    if shutdown_rx.try_recv().is_ok() {
                        break;
                    }
                }
            });
            return Self { state_tx, shutdown_tx, energy_tx, question_tx };
        }

        thread::spawn(move || {
            // MAVIS_ORB=window keeps the plain window even where an overlay
            // is possible.
            let want_overlay = !matches!(std::env::var("MAVIS_ORB").as_deref(), Ok("window"));
            #[cfg(target_os = "linux")]
            if want_overlay {
                if let Some(overlay) = overlay::connect() {
                    log::info!("Orb: floating as an overlay");
                    let channels = overlay::Channels { state_rx, energy_rx, shutdown_rx, question_rx };
                    overlay::run(overlay, channels, Box::new(on_tap), Box::new(on_answer));
                    log::info!("Orb: render thread exiting");
                    return;
                }
                log::info!("Orb: no overlay support here — using a window");
            }
            #[cfg(not(target_os = "linux"))]
            let _ = (want_overlay, &on_answer);

            let mut window = match Window::new(
                "MAVIS",
                ORB_SIZE,
                ORB_SIZE,
                WindowOptions {
                    borderless: true,
                    transparency: true,
                    resize: false,
                    scale: minifb::Scale::X1,
                    ..WindowOptions::default()
                },
            ) {
                Ok(w) => w,
                Err(e) => {
                    log::error!("Orb: failed to create window: {}", e);
                    return;
                }
            };

            // MAVIS_ORB_POS=x,y places the orb at startup — e.g. "1750,60"
            // for the top-right corner. Dragging depends on the windowing
            // backend honouring set_position (X11/XWayland do; native
            // Wayland forbids a client positioning itself), so this gives a
            // way to park it out of the way regardless.
            if let Ok(pos) = std::env::var("MAVIS_ORB_POS") {
                match pos.split_once(',') {
                    Some((x, y)) => {
                        match (x.trim().parse::<isize>(), y.trim().parse::<isize>()) {
                            (Ok(x), Ok(y)) => {
                                window.set_position(x, y);
                                log::info!("Orb: positioned at {},{}", x, y);
                            }
                            _ => log::warn!("Orb: MAVIS_ORB_POS must be two integers, e.g. 1750,60"),
                        }
                    }
                    None => log::warn!("Orb: MAVIS_ORB_POS must be 'x,y', e.g. 1750,60"),
                }
            }


            let mut buffer: Vec<u32> = vec![0; BUFFER_LEN];
            let mut hide = AutoHide::new(crate::listen::setting("orb", "hide_after"), Instant::now());
            let mut current_state = OrbState::Idle;
            let mut current_energy = 0.0f32;
            let mut voice = 0.0f32;
            let start = Instant::now();
            let mut last_frame = Instant::now();

            let mut is_dragging = false;
            let mut was_mouse_down = false;
            let mut drag_anchor: (f32, f32) = (0.0, 0.0);
            // How long the button has been held, and how far it has moved.
            let mut pressed_at = Instant::now();
            let mut travel = 0.0f32;

            while window.is_open() && !window.is_key_down(Key::Escape) {
                // Poll state updates
                while let Ok(s) = state_rx.try_recv() {
                    current_state = s;
                }
                // No bubble in a plain window: questions are answered aloud.
                while question_rx.try_recv().is_ok() {}

                // Poll energy updates from VAD
                while let Ok(e) = energy_rx.try_recv() {
                    // Peak-hold: new energy replaces only if louder
                    current_energy = current_energy.max(e);
                }
                let dt = last_frame.elapsed().as_secs_f32();
                last_frame = Instant::now();
                // Exponential decay so the level trails off smoothly
                current_energy *= fade(dt);

                // Graceful shutdown
                if shutdown_rx.try_recv().is_ok() {
                    break;
                }

                // Drag-to-move.
                //
                // MouseMode::Pass, not Clamp: Clamp restricts the reported
                // cursor to the window's own 80×80 bounds, so the moment the
                // pointer left the orb the reading saturated and the window
                // stopped tracking it — the "only moves a few pixels" bug.
                //
                // Note this only works where the backend honours
                // set_position (X11/XWayland). On native Wayland the
                // protocol forbids a client positioning its own window, so
                // placement is the compositor's job — use its own move
                // binding (typically Mod+drag) or a window rule instead.
                let mouse_down = window.get_mouse_down(MouseButton::Left);
                let mouse_pos = window.get_mouse_pos(MouseMode::Pass).unwrap_or((0.0, 0.0));

                if mouse_down && !was_mouse_down {
                    is_dragging = true;
                    drag_anchor = mouse_pos;
                    pressed_at = Instant::now();
                    travel = 0.0;
                } else if !mouse_down {
                    if was_mouse_down && is_tap(pressed_at.elapsed(), travel) {
                        on_tap();
                    }
                    is_dragging = false;
                }
                was_mouse_down = mouse_down;

                if is_dragging {
                    let win_pos = window.get_position();
                    // Move by how far the pointer has travelled since the
                    // grab, relative to where it grabbed.
                    let dx = mouse_pos.0 - drag_anchor.0;
                    let dy = mouse_pos.1 - drag_anchor.1;
                    if dx.abs() >= 1.0 || dy.abs() >= 1.0 {
                        // Summed: the window follows the pointer, so the
                        // offset from the anchor stays small while dragging.
                        travel += dx.abs().max(dy.abs());
                        let new_x = win_pos.0 + dx as isize;
                        let new_y = win_pos.1 + dy as isize;
                        window.set_position(new_x, new_y);
                    }
                }

                voice = follow(voice, voice_level(), dt);
                let shown = hide.step(current_state, Instant::now(), dt);
                let interval = if shown == 0.0 { HIDDEN_FRAME } else { frame_interval(current_state, is_dragging) };
                window.limit_update_rate(Some(interval.max(Duration::from_millis(16))));
                let elapsed = start.elapsed().as_secs_f32();
                render_orb(&mut buffer, elapsed, current_state, level(current_state, current_energy, voice));
                buffer.iter_mut().for_each(|p| *p = faded(*p, shown));

                if let Err(e) = window.update_with_buffer(&buffer, ORB_SIZE, ORB_SIZE) {
                    log::error!("Orb: render error: {}", e);
                    break;
                }
            }

            log::info!("Orb: render thread exiting");
        });

        Orb {
            state_tx,
            shutdown_tx,
            energy_tx,
            question_tx,
        }
    }

    /// Show a question in the bubble, or close it with None.
    pub fn ask(&self, question: Option<Question>) {
        let _ = self.question_tx.send(question);
    }

    pub fn set_state(&self, state: OrbState) {
        let _ = self.state_tx.send(state);
    }

    pub fn set_energy(&self, energy: f32) {
        let _ = self.energy_tx.send(energy);
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(());
    }
}

fn render_orb(buffer: &mut [u32], time: f32, state: OrbState, level: f32) {
    crate::ui::marble::render(buffer, ORB_SIZE, time, state, level);
}

/// 0xAARRGGBB with straight alpha → premultiplied, which Wayland expects.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn premultiplied(p: u32) -> u32 {
    let a = p >> 24;
    let scale = |c: u32| (c * a + 127) / 255;
    (a << 24) | (scale((p >> 16) & 0xff) << 16) | (scale((p >> 8) & 0xff) << 8) | scale(p & 0xff)
}

// ---------------------------------------------------------------------------
// The orb as a Wayland layer-shell overlay
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod overlay {
    use super::{fade, faded, follow, frame_interval, is_tap, level, premultiplied, render_orb, voice_level, AutoHide, OrbState, Question, BUFFER_LEN, HIDDEN_FRAME, ORB_SIZE};
    use crate::ui::bubble::{self, Bubble};
    use smithay_client_toolkit::{
        compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region},
        delegate_registry,
        output::{OutputHandler, OutputState},
        reexports::client::{
            globals::{registry_queue_init, GlobalList},
            protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
            Connection, EventQueue, QueueHandle,
        },
        registry::{ProvidesRegistryState, RegistryState},
        registry_handlers,
        reexports::protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_v1::ZwpRelativePointerV1,
        seat::{
            pointer::{PointerEvent, PointerEventKind, PointerHandler},
            relative_pointer::{RelativeMotionEvent, RelativePointerHandler, RelativePointerState},
            Capability, SeatHandler, SeatState,
        },
        shell::{
            wlr_layer::{
                Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
                LayerSurfaceConfigure,
            },
            WaylandSurface,
        },
        shm::{slot::SlotPool, Shm, ShmHandler},
    };
    use std::sync::mpsc::Receiver;
    use std::time::Instant;

    const BTN_LEFT: u32 = 0x110;
    const SIZE: i32 = ORB_SIZE as i32;
    /// Space between the orb's glass and the tip of its bubble's tail: the
    /// orb's own picture has a clear edge, so none is added.
    const GAP: i32 = 0;

    /// What the orb is told from outside its thread.
    pub struct Channels {
        pub state_rx: Receiver<OrbState>,
        pub energy_rx: Receiver<f32>,
        pub shutdown_rx: Receiver<()>,
        pub question_rx: Receiver<Option<Question>>,
    }

    /// The bubble's own overlay surface, beside the orb.
    struct BubbleLayer {
        layer: LayerSurface,
        pool: SlotPool,
        bubble: Bubble,
        configured: bool,
        pressed: bool,
        /// The question shown, for the click to name.
        question: String,
    }

    /// A Wayland connection that has everything an overlay needs.
    pub struct Connected {
        conn: Connection,
        globals: GlobalList,
        queue: EventQueue<OrbLayer>,
        compositor: CompositorState,
        layer_shell: LayerShell,
        shm: Shm,
    }

    /// Some when this is a Wayland session whose compositor has the layer
    /// shell; None sends the caller to the window.
    pub fn connect() -> Option<Connected> {
        std::env::var_os("WAYLAND_DISPLAY")?;
        let conn = Connection::connect_to_env().ok()?;
        let (globals, queue) = registry_queue_init::<OrbLayer>(&conn).ok()?;
        let qh = queue.handle();
        Some(Connected {
            compositor: CompositorState::bind(&globals, &qh).ok()?,
            layer_shell: LayerShell::bind(&globals, &qh).ok()?,
            shm: Shm::bind(&globals, &qh).ok()?,
            conn,
            globals,
            queue,
        })
    }

    /// Where the orb sits: MAVIS_ORB_POS=x,y from the top left, else near
    /// the top right corner.
    fn placement() -> (Anchor, i32, i32) {
        let from_env = std::env::var("MAVIS_ORB_POS").ok().and_then(|p| {
            let (x, y) = p.split_once(',')?;
            Some((x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?))
        });
        match from_env {
            Some((x, y)) => (Anchor::TOP | Anchor::LEFT, y.max(0), x.max(0)),
            None => (Anchor::TOP | Anchor::RIGHT, 60, 20),
        }
    }

    struct Press {
        anchor: (f64, f64),
        at: Instant,
        travel: f32,
        // Where the pointer is now, in the orb's coordinates at the press.
        to: (f64, f64),
        // Followed live from relative motion: the drag so far, unrounded.
        moved: (f64, f64),
        start: (i32, i32),
    }

    pub struct OrbLayer {
        registry_state: RegistryState,
        seat_state: SeatState,
        output_state: OutputState,
        shm: Shm,
        pool: SlotPool,
        layer: LayerSurface,
        pointer: Option<wl_pointer::WlPointer>,
        relative: RelativePointerState,
        relative_pointer: Option<ZwpRelativePointerV1>,
        output: Option<wl_output::WlOutput>,
        configured: bool,
        exit: bool,
        // Distance from the top, and from the anchored side.
        top: i32,
        side: i32,
        from_left: bool,
        press: Option<Press>,
        on_tap: Box<dyn Fn() + Send>,
        on_answer: Box<dyn Fn(bool, String) + Send>,
        state_rx: Receiver<OrbState>,
        energy_rx: Receiver<f32>,
        shutdown_rx: Receiver<()>,
        question_rx: Receiver<Option<Question>>,
        compositor: CompositorState,
        layer_shell: LayerShell,
        anchor: Anchor,
        bubble: Option<BubbleLayer>,
        state: OrbState,
        energy: f32,
        voice: f32,
        start: Instant,
        last_frame: Instant,
        pixels: Vec<u32>,
        hide: AutoHide,
        /// Hidden, clicks go through to what's under the orb.
        passing_clicks: bool,
    }

    pub fn run(connected: Connected, channels: Channels, on_tap: Box<dyn Fn() + Send>, on_answer: Box<dyn Fn(bool, String) + Send>) {
        let Channels { state_rx, energy_rx, shutdown_rx, question_rx } = channels;
        let Connected { conn, globals, mut queue, compositor, layer_shell, shm } = connected;
        let qh = queue.handle();
        let surface = compositor.create_surface(&qh);
        let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("mavis-orb"), None);
        let (anchor, top, side) = placement();
        let from_left = anchor.contains(Anchor::LEFT);
        layer.set_anchor(anchor);
        layer.set_size(SIZE as u32, SIZE as u32);
        // Never the keyboard's: typing stays in the user's window.
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let mut orb = OrbLayer {
            registry_state: RegistryState::new(&globals),
            seat_state: SeatState::new(&globals, &qh),
            output_state: OutputState::new(&globals, &qh),
            pool: match SlotPool::new(BUFFER_LEN * 4 * 2, &shm) {
                Ok(pool) => pool,
                Err(e) => {
                    log::error!("Orb: no shared memory for the overlay: {}", e);
                    return;
                }
            },
            shm,
            layer,
            pointer: None,
            relative: RelativePointerState::bind(&globals, &qh),
            relative_pointer: None,
            output: None,
            configured: false,
            exit: false,
            top,
            side,
            from_left,
            press: None,
            on_tap,
            on_answer,
            state_rx,
            energy_rx,
            shutdown_rx,
            question_rx,
            compositor,
            layer_shell,
            anchor,
            bubble: None,
            state: OrbState::Idle,
            energy: 0.0,
            voice: 0.0,
            start: Instant::now(),
            last_frame: Instant::now(),
            pixels: vec![0; BUFFER_LEN],
            hide: AutoHide::new(crate::listen::setting("orb", "hide_after"), Instant::now()),
            passing_clicks: false,
        };
        orb.apply_margins();
        orb.layer.commit();
        // Questions are clicked in the bubble only if it can show text.
        let ready = bubble::ready_flag();
        ready.store(bubble::font().is_some(), std::sync::atomic::Ordering::Relaxed);
        if bubble::font().is_none() {
            log::warn!("Orb: no font found, so risky questions are answered aloud instead of in a bubble");
        }

        while !orb.exit {
            if let Err(e) = queue.blocking_dispatch(&mut orb) {
                log::error!("Orb: overlay connection lost: {}", e);
                break;
            }
        }
        ready.store(false, std::sync::atomic::Ordering::Relaxed);
        drop(conn);
    }

    impl OrbLayer {
        /// The logical size of the screen the orb is on, so it can't be
        /// dragged off it.
        fn screen(&self) -> (i32, i32) {
            self.output
                .as_ref()
                .and_then(|o| self.output_state.info(o))
                .and_then(|info| info.logical_size)
                .unwrap_or((i32::MAX, i32::MAX))
        }

        /// Put the orb at `start` moved by (dx, dy), kept on screen.
        fn place(&mut self, start: (i32, i32), dx: i32, dy: i32) {
            let (width, height) = self.screen();
            self.top = (start.0 + dy).clamp(0, (height - SIZE).max(0));
            let side = start.1 + if self.from_left { dx } else { -dx };
            self.side = side.clamp(0, (width - SIZE).max(0));
            self.apply_margins();
            self.layer.commit();
            self.place_bubble();
        }

        /// Beside the orb, on the side facing into the screen; on the other
        /// side if there's no room. Kept on screen, its tail at the orb.
        fn place_bubble(&mut self) {
            let (width, height) = self.screen();
            let (orb_top, orb_side, from_left) = (self.top, self.side, self.from_left);
            let Some(b) = self.bubble.as_mut() else { return };
            let (w, h) = (b.bubble.width(), b.bubble.height);
            let inward = orb_side + SIZE + GAP;
            let fits = inward + w <= width;
            let side = if fits { inward } else { (orb_side - GAP - w).max(0) };
            let top = orb_top.min((height - h).max(0));
            // Inward from a left anchor is to the orb's right: the tail
            // then points left, back at it.
            let tail_left = fits == from_left;
            let redraw = b.bubble.point_at(tail_left, orb_top + SIZE / 2 - top);
            if from_left {
                b.layer.set_margin(top, 0, 0, side);
            } else {
                b.layer.set_margin(top, side, 0, 0);
            }
            b.layer.commit();
            if redraw && b.configured {
                self.draw_bubble();
            }
        }

        /// Open the bubble for `question`, replacing any open one.
        fn open_bubble(&mut self, question: Question, qh: &QueueHandle<Self>) {
            self.bubble = None;
            let id = question.id.clone();
            let bubble = Bubble::new(question, ORB_SIZE, bubble::font());
            let (w, h) = (bubble.width(), bubble.height);
            let Ok(pool) = SlotPool::new((w * h * 4 * 2) as usize, &self.shm) else {
                log::error!("Orb: no shared memory for the bubble");
                return;
            };
            let surface = self.compositor.create_surface(qh);
            let layer = self.layer_shell.create_layer_surface(qh, surface, Layer::Overlay, Some("mavis-bubble"), None);
            layer.set_anchor(self.anchor);
            layer.set_size(w as u32, h as u32);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            self.bubble = Some(BubbleLayer { layer, pool, bubble, configured: false, pressed: false, question: id });
            self.place_bubble();
        }

        fn draw_bubble(&mut self) {
            let Some(b) = self.bubble.as_mut() else { return };
            let (w, h) = (b.bubble.width(), b.bubble.height);
            let mut pixels = vec![0u32; (w * h) as usize];
            b.bubble.render(&mut pixels, bubble::font());
            let Ok((buffer, canvas)) = b.pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888) else { return };
            for (chunk, p) in canvas.as_chunks_mut::<4>().0.iter_mut().zip(&pixels) {
                chunk.copy_from_slice(&premultiplied(*p).to_le_bytes());
            }
            let surface = b.layer.wl_surface();
            surface.damage_buffer(0, 0, w, h);
            if buffer.attach_to(surface).is_ok() {
                b.layer.commit();
            }
        }

        /// A click on a button answers; the wheel scrolls the list.
        fn bubble_pointer(&mut self, event: &PointerEvent) {
            let Some(b) = self.bubble.as_mut() else { return };
            match event.kind {
                PointerEventKind::Press { button: BTN_LEFT, .. } => b.pressed = true,
                PointerEventKind::Release { button: BTN_LEFT, .. } if b.pressed => {
                    b.pressed = false;
                    if let Some(yes) = b.bubble.hit(event.position.0, event.position.1) {
                        let question = std::mem::take(&mut b.question);
                        self.bubble = None;
                        (self.on_answer)(yes, question);
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let dy = if vertical.absolute != 0.0 { vertical.absolute } else { vertical.discrete as f64 * 20.0 };
                    if b.bubble.scroll_by(dy) {
                        self.draw_bubble();
                    }
                }
                _ => {}
            }
        }

        fn apply_margins(&self) {
            if self.from_left {
                self.layer.set_margin(self.top, 0, 0, self.side);
            } else {
                self.layer.set_margin(self.top, self.side, 0, 0);
            }
        }

        /// Hidden, an empty input region lets clicks through; shown, the
        /// whole orb takes them again.
        fn pass_clicks(&mut self, pass: bool) {
            if pass == self.passing_clicks {
                return;
            }
            let surface = self.layer.wl_surface();
            if pass {
                match Region::new(&self.compositor) {
                    Ok(empty) => surface.set_input_region(Some(empty.wl_region())),
                    Err(_) => return,
                }
            } else {
                surface.set_input_region(None);
            }
            self.passing_clicks = pass;
        }

        fn draw(&mut self, qh: &QueueHandle<Self>) {
            while let Ok(s) = self.state_rx.try_recv() {
                self.state = s;
            }
            while let Ok(e) = self.energy_rx.try_recv() {
                self.energy = self.energy.max(e);
            }
            while let Ok(question) = self.question_rx.try_recv() {
                match question {
                    Some(q) if bubble::ready() => self.open_bubble(q, qh),
                    _ => self.bubble = None,
                }
            }
            let dt = self.last_frame.elapsed().as_secs_f32();
            self.last_frame = Instant::now();
            self.energy *= fade(dt);
            if self.shutdown_rx.try_recv().is_ok() {
                self.exit = true;
                return;
            }

            self.voice = follow(self.voice, voice_level(), dt);
            let level = level(self.state, self.energy, self.voice);
            let shown = self.hide.step(self.state, Instant::now(), dt);
            self.pass_clicks(shown == 0.0);
            render_orb(&mut self.pixels, self.start.elapsed().as_secs_f32(), self.state, level);
            let Ok((buffer, canvas)) = self.pool.create_buffer(SIZE, SIZE, SIZE * 4, wl_shm::Format::Argb8888)
            else {
                return;
            };
            for (chunk, p) in canvas.as_chunks_mut::<4>().0.iter_mut().zip(&self.pixels) {
                chunk.copy_from_slice(&premultiplied(faded(*p, shown)).to_le_bytes());
            }
            let surface = self.layer.wl_surface();
            surface.damage_buffer(0, 0, SIZE, SIZE);
            surface.frame(qh, FrameCallbackData(surface.clone()));
            if buffer.attach_to(surface).is_ok() {
                self.layer.commit();
            }
        }

        fn pointer(&mut self, event: &PointerEvent) {
            match event.kind {
                PointerEventKind::Press { button: BTN_LEFT, .. } => {
                    self.press = Some(Press {
                        anchor: event.position,
                        at: Instant::now(),
                        travel: 0.0,
                        to: event.position,
                        moved: (0.0, 0.0),
                        start: (self.top, self.side),
                    });
                }
                PointerEventKind::Motion { .. } => {
                    if let Some(press) = self.press.as_mut() {
                        press.to = event.position;
                        if self.relative_pointer.is_none() {
                            let (dx, dy) = (press.to.0 - press.anchor.0, press.to.1 - press.anchor.1);
                            press.travel = press.travel.max(dx.abs().max(dy.abs()) as f32);
                        }
                    }
                }
                PointerEventKind::Release { button: BTN_LEFT, .. } => {
                    let Some(press) = self.press.take() else { return };
                    if is_tap(press.at.elapsed(), press.travel) {
                        // A tap that wobbled a pixel or two goes back.
                        (self.top, self.side) = press.start;
                        self.apply_margins();
                        (self.on_tap)();
                        return;
                    }
                    if self.relative_pointer.is_some() {
                        return; // already where it was dragged
                    }
                    // No relative motion here: moved once, on release.
                    // Compositors differ on when a new margin takes effect,
                    // so positions during a drag can't be trusted against a
                    // moving orb; against the orb where the press began
                    // they can.
                    let dx = (press.to.0 - press.anchor.0).round() as i32;
                    let dy = (press.to.1 - press.anchor.1).round() as i32;
                    self.place(press.start, dx, dy);
                }
                _ => {}
            }
        }
    }

    impl CompositorHandler for OrbLayer {
        fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {}
        fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
        fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
            // The screen asks at its refresh rate; wait out the rest of the
            // orb's own frame time first. This thread only draws the orb.
            let interval = if self.passing_clicks { HIDDEN_FRAME } else { frame_interval(self.state, self.press.is_some()) };
            let wait = interval.saturating_sub(self.last_frame.elapsed());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
            self.draw(qh);
        }
        fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, output: &wl_output::WlOutput) {
            self.output = Some(output.clone());
        }
        fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    }

    impl OutputHandler for OrbLayer {
        fn output_state(&mut self) -> &mut OutputState {
            &mut self.output_state
        }
        fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
        fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
        fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    }

    impl LayerShellHandler for OrbLayer {
        fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
            if self.bubble.as_ref().is_some_and(|b| b.layer.wl_surface() == layer.wl_surface()) {
                self.bubble = None;
            } else {
                self.exit = true;
            }
        }
        fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, layer: &LayerSurface, _: LayerSurfaceConfigure, _: u32) {
            if let Some(b) = self.bubble.as_mut().filter(|b| b.layer.wl_surface() == layer.wl_surface()) {
                if !b.configured {
                    b.configured = true;
                    self.draw_bubble();
                }
                return;
            }
            // Drawing once starts the frame callbacks that keep it animated.
            if !self.configured {
                self.configured = true;
                self.draw(qh);
            }
        }
    }

    impl SeatHandler for OrbLayer {
        fn seat_state(&mut self) -> &mut SeatState {
            &mut self.seat_state
        }
        fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
        fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
            if capability == Capability::Pointer && self.pointer.is_none() {
                self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
                // Relative motion moves the orb with the cursor while
                // dragging, whatever the compositor does with positions.
                self.relative_pointer =
                    self.pointer.as_ref().and_then(|p| self.relative.get_relative_pointer(p, qh).ok());
            }
        }
        fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
            if capability == Capability::Pointer {
                if let Some(pointer) = self.pointer.take() {
                    pointer.release();
                }
            }
        }
        fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    }

    impl PointerHandler for OrbLayer {
        fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
            for event in events {
                if &event.surface == self.layer.wl_surface() {
                    self.pointer(event);
                } else if self.bubble.as_ref().is_some_and(|b| &event.surface == b.layer.wl_surface()) {
                    self.bubble_pointer(event);
                }
            }
        }
    }

    impl RelativePointerHandler for OrbLayer {
        fn relative_pointer_motion(
            &mut self,
            _: &Connection,
            _: &QueueHandle<Self>,
            _: &ZwpRelativePointerV1,
            _: &wl_pointer::WlPointer,
            event: RelativeMotionEvent,
        ) {
            let Some(press) = self.press.as_mut() else { return };
            press.moved.0 += event.delta.0;
            press.moved.1 += event.delta.1;
            press.travel = press.travel.max(press.moved.0.abs().max(press.moved.1.abs()) as f32);
            let (start, dx, dy) = (press.start, press.moved.0.round() as i32, press.moved.1.round() as i32);
            self.place(start, dx, dy);
        }
    }

    impl ShmHandler for OrbLayer {
        fn shm_state(&mut self) -> &mut Shm {
            &mut self.shm
        }
    }

    delegate_registry!(OrbLayer);

    impl ProvidesRegistryState for OrbLayer {
        fn registry(&mut self) -> &mut RegistryState {
            &mut self.registry_state
        }
        registry_handlers![OutputState, SeatState];
    }

    smithay_client_toolkit::delegate_dispatch2!(OrbLayer);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off unless set; set, the orb fades after the time with nothing
    /// happening, comes back when MAVIS speaks or takes a request, and a
    /// sound it only heard doesn't bring it back.
    #[test]
    fn the_orb_hides_after_a_while_and_comes_back() {
        let t0 = Instant::now();
        let at = |s: f32| t0 + Duration::from_secs_f32(s);
        let mut never = AutoHide::new(None, t0);
        assert_eq!(never.step(OrbState::Idle, at(999.0), 1.0), 1.0);
        assert_eq!(AutoHide::new(Some("0".into()), t0).step(OrbState::Idle, at(999.0), 1.0), 1.0);

        let mut hide = AutoHide::new(Some("10".into()), t0);
        assert_eq!(hide.step(OrbState::Idle, at(5.0), 0.1), 1.0);
        assert_eq!(hide.step(OrbState::Idle, at(11.0), 1.0), 0.0, "hidden after 10 s");
        // Heard something, let it go: still hidden.
        hide.step(OrbState::Listening, at(12.0), 1.0);
        hide.step(OrbState::Thinking, at(12.1), 1.0);
        assert_eq!(hide.step(OrbState::Idle, at(12.4), 1.0), 0.0);
        // A request taken up: back.
        hide.step(OrbState::Thinking, at(20.0), 0.1);
        assert_eq!(hide.step(OrbState::Thinking, at(20.8), 1.0), 1.0);
        hide.step(OrbState::Idle, at(40.0), 1.0);
        assert_eq!(hide.step(OrbState::Speaking, at(41.0), 1.0), 1.0, "speaking shows it");
    }

    #[test]
    fn a_faded_pixel_keeps_its_colour() {
        assert_eq!(faded(0xff10_2030, 1.0), 0xff10_2030);
        assert_eq!(faded(0xff10_2030, 0.0), 0x0010_2030);
        assert_eq!(faded(0xc810_2030, 0.5) >> 24, 100);
    }

    #[test]
    fn colours_are_premultiplied_for_wayland() {
        assert_eq!(premultiplied(0xff10_2030), 0xff10_2030);
        assert_eq!(premultiplied(0x0000_00ff) >> 24, 0);
        assert_eq!(premultiplied(0x0000_00ff) & 0xff, 0);
        assert_eq!(premultiplied(0x80ff_ffff), 0x8080_8080);
    }

    #[test]
    fn a_quick_still_click_is_a_tap() {
        assert!(is_tap(Duration::from_millis(120), 0.0));
        assert!(is_tap(Duration::from_millis(400), 3.0));
    }

    #[test]
    fn talking_follows_mavis_voice_and_listening_the_microphone() {
        assert_eq!(level(OrbState::Speaking, 0.05, 0.3), 0.3);
        assert_eq!(level(OrbState::Asking, 0.05, 0.3), 0.3);
        assert_eq!(level(OrbState::Listening, 0.025, 0.3), 0.5);
        assert_eq!(level(OrbState::Listening, 0.5, 0.0), 1.0);
        assert_eq!(level(OrbState::Idle, 0.05, 0.3), 0.0, "room noise while idle");
    }

    #[test]
    fn the_level_jumps_up_and_falls_away() {
        assert_eq!(follow(0.2, 0.9, 1.0 / 60.0), 0.9);
        let after = follow(0.9, 0.0, 1.0 / 60.0);
        assert!((after - 0.9 * 0.92).abs() < 1e-4);
    }

    #[test]
    fn it_fades_at_the_same_speed_at_any_frame_rate() {
        let at_60 = (0..60).fold(1.0, |l, _| follow(l, 0.0, 1.0 / 60.0));
        let at_30 = (0..30).fold(1.0, |l, _| follow(l, 0.0, 1.0 / 30.0));
        assert!((at_60 - at_30).abs() < 1e-4, "{} vs {}", at_60, at_30);
    }

    #[test]
    fn it_draws_less_often_when_it_can() {
        assert_eq!(frame_interval(OrbState::Idle, false), Duration::from_millis(33));
        assert_eq!(frame_interval(OrbState::Speaking, false), Duration::from_millis(33));
        assert_eq!(frame_interval(OrbState::Asleep, false), Duration::from_millis(100));
        assert_eq!(frame_interval(OrbState::Asleep, true), Duration::ZERO, "dragged: follow the pointer");
    }

    #[test]
    fn a_drag_or_a_long_press_is_not() {
        assert!(!is_tap(Duration::from_millis(120), 30.0), "moved");
        assert!(!is_tap(Duration::from_millis(900), 0.0), "held");
    }
}