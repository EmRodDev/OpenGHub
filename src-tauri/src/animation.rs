//! Per-key lighting OpenGHub plays itself on keyboards:
//!
//! - **Animations** (G HUB's LIGHTSYNC ANIMATIONS): a sequence of Freestyle
//!   frames. Each frame shows for its duration and, with a curve, eases into
//!   the next one; G HUB's own keyframe effects (Verticool, Ocean Wave,
//!   Lightning, …) are imported into this same shape, curves and all.
//! - **Starlight**: random keys twinkle between a sky and a star colour.
//! - **Echo Press**: a key lights up when pressed and fades back.
//! - **Sound wave**: the music's spectrum drawn across the keys.
//!
//! Only keys whose colour changed are written after the first frame, which
//! keeps a wireless keyboard responsive; fades are sampled against the clock,
//! so a slow link drops steps instead of slowing the animation down.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use tauri::Manager;

use crate::lightfx::{self, Rgb};
use crate::lightsync::SoftwareEffect;
use crate::state::DeviceManager;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    /// LED id (as a string key) → `#rrggbb`; missing keys are off.
    #[serde(default)]
    pub keys: HashMap<String, String>,
    /// How long this frame shows, in ms.
    #[serde(default = "default_frame_ms")]
    pub duration_ms: u32,
    /// G HUB curve easing this frame into the next (`LINEAR`, `NONE`,
    /// `INCIRC`, …). Without one the animation's `transition` decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<String>,
}

fn default_frame_ms() -> u32 {
    300
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Animation {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub frames: Vec<Frame>,
    /// `cycle` | `reverse` | `bounce` | `random`
    #[serde(default = "default_cycle")]
    pub cycle: String,
    /// `none` | `fade`
    #[serde(default = "default_transition")]
    pub transition: String,
    /// The G HUB effect this was imported from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// G HUB's speed for it: ms per frame-length unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<u32>,
}

fn default_cycle() -> String {
    "cycle".into()
}
fn default_transition() -> String {
    "fade".into()
}

/// What the animator plays on a keyboard.
#[derive(Debug, Clone, PartialEq)]
pub enum Show {
    Frames(Animation),
    /// `SoftwareEffect::Starlight` / `EchoPress` / `SoundWave` with their LED
    /// list, and the keyboard's name (Echo Press listens to its key presses).
    Software(SoftwareEffect, String),
}

type Colours = HashMap<u8, Rgb>;

fn colours(frame: &Frame) -> Colours {
    frame
        .keys
        .iter()
        .filter_map(|(led, hex)| Some((led.parse().ok()?, crate::lightsync::parse_hex(hex))))
        .collect()
}

/// Frame indices in play order, for one pass.
fn order(a: &Animation, pass: u64) -> Vec<usize> {
    let n = a.frames.len();
    match a.cycle.as_str() {
        "reverse" => (0..n).rev().collect(),
        "bounce" if n > 2 => (0..n).chain((1..n - 1).rev()).collect(),
        "random" => {
            // A cheap, deterministic shuffle per pass.
            let mut v: Vec<usize> = (0..n).collect();
            let mut rng = lightfx::Rng::new(pass);
            for i in (1..n).rev() {
                v.swap(i, rng.below(i + 1));
            }
            v
        }
        _ => (0..n).collect(),
    }
}

fn blend(a: &Colours, b: &Colours, t: f32) -> Colours {
    let mut out = Colours::new();
    for led in a.keys().chain(b.keys()) {
        let ca = a.get(led).copied().unwrap_or([0; 3]);
        let cb = b.get(led).copied().unwrap_or([0; 3]);
        out.insert(*led, lightfx::mix(ca, cb, t));
    }
    out
}

/// The curve a frame eases into the next one with.
fn curve_of<'a>(anim: &'a Animation, frame: &'a Frame) -> &'a str {
    match &frame.curve {
        Some(c) => c,
        None if anim.transition == "fade" => "LINEAR",
        None => "NONE",
    }
}

/// An evdev key code → the per-key LED id on the G915 / G815 family.
pub fn led_for_evdev(code: u16) -> Option<u8> {
    if let Some(bit) = crate::keymap::modifier_bit_for_code(code) {
        return Some(0xe0 + bit.trailing_zeros() as u8 - 0x78);
    }
    crate::keymap::usage_for_code(code).map(|u| u - 3)
}

/// How often fades and procedural effects are redrawn.
const STEP: Duration = Duration::from_millis(40);

/// Writes colours to one keyboard, sending only what changed.
struct Painter<'a> {
    manager: &'a DeviceManager,
    device: &'a str,
    shown: Option<Colours>,
}

impl Painter<'_> {
    fn show(&mut self, next: Colours) {
        let first = self.shown.is_none();
        let mut diff: Vec<(u8, Rgb)> = next
            .iter()
            .filter(|(led, c)| self.shown.as_ref().and_then(|s| s.get(led)) != Some(c))
            .map(|(l, c)| (*l, *c))
            .collect();
        // Keys lit before and absent now go dark.
        if let Some(prev) = &self.shown {
            diff.extend(prev.keys().filter(|l| !next.contains_key(l)).map(|l| (*l, [0; 3])));
        }
        if first || !diff.is_empty() {
            if let Err(e) = self.manager.set_per_key_frame(self.device, &diff, first) {
                log::debug!("animation frame not written: {e}");
            }
        }
        self.shown = Some(next);
    }
}

/// Sleeps up to `d`, waking early when the show is stopped. False if stopped.
fn wait(d: Duration, alive: &dyn Fn() -> bool) -> bool {
    let until = Instant::now() + d;
    while alive() {
        let now = Instant::now();
        if now >= until {
            return true;
        }
        std::thread::sleep((until - now).min(Duration::from_millis(100)));
    }
    false
}

fn run_frames(anim: &Animation, paint: &mut Painter, alive: &dyn Fn() -> bool) {
    let mut pass = 0u64;
    while alive() {
        let seq = order(anim, pass);
        for (i, &f) in seq.iter().enumerate() {
            let frame = &anim.frames[f];
            let here = colours(frame);
            let hold = Duration::from_millis(frame.duration_ms.clamp(20, 600_000) as u64);
            let curve = curve_of(anim, frame);
            if curve == "NONE" {
                paint.show(here);
                if !wait(hold, alive) {
                    return;
                }
                continue;
            }
            let next = colours(&anim.frames[seq[(i + 1) % seq.len()]]);
            let start = Instant::now();
            loop {
                if !alive() {
                    return;
                }
                let elapsed = start.elapsed();
                if elapsed >= hold {
                    break;
                }
                let t = elapsed.as_secs_f32() / hold.as_secs_f32();
                paint.show(blend(&here, &next, lightfx::ease(curve, t)));
                std::thread::sleep(STEP.min(hold - elapsed));
            }
        }
        pass += 1;
    }
}

fn run_starlight(leds: &[u8], star: &str, sky: &str, count: u8, speed_ms: u32, paint: &mut Painter, alive: &dyn Fn() -> bool) {
    let hex = crate::lightsync::parse_hex;
    let mut fx = lightfx::Starlight::new(hex(star), hex(sky), count, speed_ms, lightfx::Rng::seeded_from_clock());
    let epoch = Instant::now();
    while alive() {
        let now = epoch.elapsed().as_millis() as u64;
        paint.show(fx.step(leds, now).into_iter().collect());
        std::thread::sleep(STEP);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_echo(
    app: &tauri::AppHandle,
    leds: &[u8],
    echo: &str,
    rest: &str,
    speed_ms: u32,
    input_name: &str,
    paint: &mut Painter,
    alive: &dyn Fn() -> bool,
) {
    let hex = crate::lightsync::parse_hex;
    let mut fx = lightfx::EchoPress::new(hex(echo), hex(rest), speed_ms);
    let run = Arc::new(AtomicBool::new(true));
    let events = Arc::new(Mutex::new(Vec::new()));
    // The keyboard's own HID interface first: it sees every press whatever
    // holds the evdev nodes. Keyboards behind a receiver have no hidraw node
    // of their own name, so evdev stays as the fallback.
    let mut opened = crate::hidkeys::spawn_readers(input_name, Arc::clone(&run), Arc::clone(&events));
    let source = if opened > 0 { "hidraw" } else { "evdev" };
    if opened == 0 {
        opened = crate::recorder::spawn_readers(input_name, Arc::clone(&run), Arc::clone(&events));
    }
    log::info!("echo press: {} LEDs, {opened} {source} node(s) for \"{input_name}\"", leds.len());
    if opened == 0 {
        let sync = app.state::<Arc<crate::lightsync::LightSync>>();
        *sync.last_error.lock() = Some(format!(
            "Echo Press cannot see key presses: no readable hidraw or /dev/input node for \"{input_name}\"."
        ));
    }
    let epoch = Instant::now();
    paint.show(fx.step(leds, 0).into_iter().collect());
    while alive() {
        let now = epoch.elapsed().as_millis() as u64;
        let presses: Vec<(Instant, u16, bool)> = std::mem::take(&mut *events.lock());
        for (_, code, down) in presses {
            if let Some(led) = led_for_evdev(code).filter(|l| down && leds.contains(l)) {
                fx.press(led, now);
            }
        }
        // The painter writes only changes, so an idle keyboard costs nothing;
        // poll quickly then, so a press lights without delay.
        let pause = if fx.active() { STEP } else { Duration::from_millis(10) };
        paint.show(fx.step(leds, now).into_iter().collect());
        std::thread::sleep(pause);
    }
    run.store(false, Ordering::SeqCst);
}

/// Sound Wave: the music's spectrum across the keys, from the same `parec`
/// capture the audio visualizer uses.
#[allow(clippy::too_many_arguments)]
fn run_sound_wave(
    app: &tauri::AppHandle,
    leds: &[u8],
    xy: &[[f32; 2]],
    color: &str,
    background: &str,
    sensitivity: u8,
    mirror: bool,
    paint: &mut Painter,
    alive: &dyn Fn() -> bool,
) {
    let hex = crate::lightsync::parse_hex;
    let (color, background) = (hex(color), hex(background));
    // 0 % halves the levels, 50 % shows them as captured, 100 % doubles them.
    let gain = 0.5 + sensitivity.min(100) as f32 / 66.0;
    paint.show(lightfx::sound_wave(&[], leds, xy, color, background, mirror, gain).into_iter().collect());
    let source = match crate::lightsync::AudioSource::start() {
        Ok(s) => s,
        Err(e) => {
            let sync = app.state::<Arc<crate::lightsync::LightSync>>();
            *sync.last_error.lock() = Some(e.to_string());
            return;
        }
    };
    while alive() {
        let bands = source.bands();
        paint.show(lightfx::sound_wave(&bands, leds, xy, color, background, mirror, gain).into_iter().collect());
        std::thread::sleep(STEP);
    }
}

/// One running show per device; starting another stops the last.
#[derive(Default)]
pub struct Animator {
    /// Bumped to stop the device's current loop.
    generation: Mutex<HashMap<String, Arc<AtomicU64>>>,
    running: Mutex<HashMap<String, Show>>,
}

impl Animator {
    pub fn play(&self, app: tauri::AppHandle, device: &str, show: Show) {
        if self.running.lock().get(device) == Some(&show) {
            return; // already showing exactly this
        }
        self.stop(device);
        let playable = match &show {
            Show::Frames(a) => !a.frames.is_empty(),
            Show::Software(fx, _) => fx.is_per_key(),
        };
        if !playable {
            return;
        }
        let gen = Arc::clone(self.generation.lock().entry(device.to_string()).or_default());
        let mine = gen.load(Ordering::SeqCst);
        self.running.lock().insert(device.to_string(), show.clone());
        let device = device.to_string();
        std::thread::Builder::new()
            .name("animation".into())
            .spawn(move || {
                let manager = app.state::<DeviceManager>();
                let alive = || gen.load(Ordering::SeqCst) == mine;
                let mut paint = Painter { manager: &manager, device: &device, shown: None };
                match &show {
                    Show::Frames(anim) => run_frames(anim, &mut paint, &alive),
                    Show::Software(SoftwareEffect::Starlight { star, sky, count, speed_ms, leds }, _) => {
                        run_starlight(leds, star, sky, *count, *speed_ms, &mut paint, &alive)
                    }
                    Show::Software(SoftwareEffect::EchoPress { echo, rest, speed_ms, leds }, input) => {
                        run_echo(&app, leds, echo, rest, *speed_ms, input, &mut paint, &alive)
                    }
                    Show::Software(SoftwareEffect::SoundWave { color, background, sensitivity, style, leds, xy }, _) => {
                        let mirror = style == "mirror";
                        run_sound_wave(&app, leds, xy, color, background, *sensitivity, mirror, &mut paint, &alive)
                    }
                    Show::Software(..) => {}
                }
            })
            .ok();
    }

    pub fn stop(&self, device: &str) {
        if let Some(g) = self.generation.lock().get(device) {
            g.fetch_add(1, Ordering::SeqCst);
        }
        self.running.lock().remove(device);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anim(cycle: &str, n: usize) -> Animation {
        Animation {
            name: String::new(),
            frames: (0..n).map(|_| Frame { keys: HashMap::new(), duration_ms: 100, curve: None }).collect(),
            cycle: cycle.into(),
            transition: "none".into(),
            source: None,
            speed: None,
        }
    }

    #[test]
    fn play_orders() {
        assert_eq!(order(&anim("cycle", 3), 0), vec![0, 1, 2]);
        assert_eq!(order(&anim("reverse", 3), 0), vec![2, 1, 0]);
        assert_eq!(order(&anim("bounce", 4), 0), vec![0, 1, 2, 3, 2, 1]);
        let mut r = order(&anim("random", 5), 7);
        r.sort();
        assert_eq!(r, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn fade_halfway() {
        let a: Colours = [(1, [0, 0, 0])].into();
        let b: Colours = [(1, [200, 100, 50])].into();
        assert_eq!(blend(&a, &b, 0.5)[&1], [100, 50, 25]);
    }

    #[test]
    fn frame_curve_overrides_the_transition() {
        let mut a = anim("cycle", 2);
        assert_eq!(curve_of(&a, &a.frames[0]), "NONE");
        a.transition = "fade".into();
        assert_eq!(curve_of(&a, &a.frames[0]), "LINEAR");
        a.frames[0].curve = Some("INCIRC".into());
        assert_eq!(curve_of(&a, &a.frames[0]), "INCIRC");
    }

    #[test]
    fn older_animations_still_load() {
        let a: Animation = serde_json::from_str(r##"{"name":"x","frames":[{"keys":{"1":"#ff0000"},"durationMs":50}],"cycle":"bounce","transition":"none"}"##).unwrap();
        assert_eq!(a.frames[0].curve, None);
        assert_eq!(a.source, None);
    }

    #[test]
    fn evdev_codes_map_to_g915_leds() {
        // KEY_A (30) → usage 0x04 → LED 0x01; KEY_LEFTCTRL (29) → usage 0xe0 → LED 0x68.
        assert_eq!(led_for_evdev(30), Some(0x01));
        assert_eq!(led_for_evdev(29), Some(0x68));
    }
}
