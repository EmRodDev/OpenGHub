//! The maths of OpenGHub's software lighting effects, free of any device or
//! UI code: G HUB's easing curves, Starlight and Echo Press. The animator
//! (`animation.rs`) and the zone streamer (`lightsync.rs`) drive these and
//! write the colours out.

use std::collections::HashMap;

pub type Rgb = [u8; 3];

/// Blends `a` towards `b`. `t` may leave 0..1 (the back easings overshoot);
/// the result is clamped per channel.
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let ch = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round().clamp(0.0, 255.0) as u8;
    [ch(0), ch(1), ch(2)]
}

/// Control points of G HUB's named curves. The first ten are what G HUB's
/// editor offers (copied from its own preview CSS); the rest are the standard
/// easings it also knows by name.
fn bezier_for(curve: &str) -> Option<(f32, f32, f32, f32)> {
    Some(match curve {
        "INOUTQUAD" => (0.45, 0.0, 0.55, 1.0),
        "OUTINQUAD" => (0.5, 1.0, 0.5, 0.0),
        "INOUTCUBIC" => (0.65, 0.0, 0.35, 1.0),
        "OUTCIRC" => (0.0, 0.55, 0.45, 1.0),
        "INCIRC" => (0.55, 0.0, 1.0, 0.45),
        "OUTINCUBIC" => (0.3, 1.0, 0.7, 0.0),
        "INOUTCIRC" => (0.85, 0.0, 0.15, 1.0),
        "OUTINBACK" => (0.25, 1.3, 0.75, -0.3),
        "INQUAD" => (0.11, 0.0, 0.5, 0.0),
        "OUTQUAD" => (0.5, 1.0, 0.89, 1.0),
        "INCUBIC" => (0.32, 0.0, 0.67, 0.0),
        "OUTCUBIC" => (0.33, 1.0, 0.68, 1.0),
        "INQUART" => (0.5, 0.0, 0.75, 0.0),
        "OUTQUART" => (0.25, 1.0, 0.5, 1.0),
        "INOUTQUART" => (0.76, 0.0, 0.24, 1.0),
        "INQUINT" => (0.64, 0.0, 0.78, 0.0),
        "OUTQUINT" => (0.22, 1.0, 0.36, 1.0),
        "INOUTQUINT" => (0.83, 0.0, 0.17, 1.0),
        "INSINE" => (0.12, 0.0, 0.39, 0.0),
        "OUTSINE" => (0.61, 1.0, 0.88, 1.0),
        "INOUTSINE" => (0.37, 0.0, 0.63, 1.0),
        "INEXPO" => (0.7, 0.0, 0.84, 0.0),
        "OUTEXPO" => (0.16, 1.0, 0.3, 1.0),
        "INOUTEXPO" => (0.87, 0.0, 0.13, 1.0),
        "INBACK" => (0.36, 0.0, 0.66, -0.56),
        "OUTBACK" => (0.34, 1.56, 0.64, 1.0),
        "INOUTBACK" => (0.68, -0.6, 0.32, 1.6),
        _ => return None,
    })
}

/// CSS `cubic-bezier(x1, y1, x2, y2)` at time `t`: solve x(s) = t, return y(s).
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let coord = |p1: f32, p2: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * p1 + 3.0 * u * s * s * p2 + s * s * s
    };
    // x is monotonic in s for x1, x2 in 0..1: bisect, which cannot diverge.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..30 {
        let mid = (lo + hi) / 2.0;
        if coord(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    coord(y1, y2, (lo + hi) / 2.0)
}

/// Progress of the move from one frame to the next at `t` (0..1) for one of
/// G HUB's curve names. `NONE` holds the frame until the end; unknown names
/// (elastic, bounce) run linear.
pub fn ease(curve: &str, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match curve {
        "NONE" => 0.0,
        "LINEAR" | "" => t,
        c => bezier_for(c).map(|(a, b, c, d)| cubic_bezier(a, b, c, d, t)).unwrap_or(t),
    }
}

/// Small xorshift generator: random enough for twinkling, no dependency.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub fn seeded_from_clock() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x5eed);
        Rng::new(nanos)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Uniform in 0..1.
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// G HUB's Starlight: random keys (or zones) fade in from the sky colour to
/// the star colour and back out, each over `speed_ms`.
#[derive(Debug, Clone)]
pub struct Starlight {
    pub star: Rgb,
    pub sky: Rgb,
    /// 5–100: how much of the device twinkles at once.
    pub count: u8,
    pub speed_ms: u32,
    /// Lit stars: LED → when it started (ms).
    stars: HashMap<u8, u64>,
    last_ms: Option<u64>,
    /// Fractional stars owed, so slow rates still spawn.
    owed: f32,
    rng: Rng,
}

impl Starlight {
    pub fn new(star: Rgb, sky: Rgb, count: u8, speed_ms: u32, rng: Rng) -> Self {
        Starlight { star, sky, count, speed_ms: speed_ms.max(50), stars: HashMap::new(), last_ms: None, owed: 0.0, rng }
    }

    /// How many stars are lit at once on average, out of `n`.
    fn target(&self, n: usize) -> f32 {
        // At 100 about half the keys twinkle; more just looks like noise.
        (n as f32 * self.count.clamp(1, 100) as f32 / 200.0).max(0.35)
    }

    /// Every LED's colour at `now_ms`.
    pub fn step(&mut self, leds: &[u8], now_ms: u64) -> Vec<(u8, Rgb)> {
        let life = self.speed_ms as u64;
        self.stars.retain(|led, start| now_ms.saturating_sub(*start) < life && leds.contains(led));
        let dt = self.last_ms.map(|l| now_ms.saturating_sub(l)).unwrap_or(0) as f32;
        self.last_ms = Some(now_ms);
        // Spawn at the rate that keeps `target` stars alive, with jitter so
        // they do not fall into step with each other.
        self.owed += self.target(leds.len()) * dt / life as f32 * (0.5 + self.rng.unit());
        while self.owed >= 1.0 {
            self.owed -= 1.0;
            let free: Vec<u8> = leds.iter().copied().filter(|l| !self.stars.contains_key(l)).collect();
            if free.is_empty() {
                self.owed = 0.0;
                break;
            }
            let led = free[self.rng.below(free.len())];
            self.stars.insert(led, now_ms);
        }
        leds.iter()
            .map(|led| {
                let level = self
                    .stars
                    .get(led)
                    .map(|s| {
                        let t = now_ms.saturating_sub(*s) as f32 / life as f32;
                        (std::f32::consts::PI * t).sin().max(0.0)
                    })
                    .unwrap_or(0.0);
                (*led, mix(self.sky, self.star, level))
            })
            .collect()
    }
}

/// G HUB's Echo Press: a pressed key lights in the echo colour and fades back
/// to the rest colour over `speed_ms`.
#[derive(Debug, Clone)]
pub struct EchoPress {
    pub echo: Rgb,
    pub rest: Rgb,
    pub speed_ms: u32,
    pressed: HashMap<u8, u64>,
}

impl EchoPress {
    pub fn new(echo: Rgb, rest: Rgb, speed_ms: u32) -> Self {
        EchoPress { echo, rest, speed_ms: speed_ms.max(50), pressed: HashMap::new() }
    }

    pub fn press(&mut self, led: u8, now_ms: u64) {
        self.pressed.insert(led, now_ms);
    }

    /// Whether any key is still fading.
    pub fn active(&self) -> bool {
        !self.pressed.is_empty()
    }

    /// Every LED's colour at `now_ms`.
    pub fn step(&mut self, leds: &[u8], now_ms: u64) -> Vec<(u8, Rgb)> {
        let life = self.speed_ms as u64;
        self.pressed.retain(|_, start| now_ms.saturating_sub(*start) < life);
        leds.iter()
            .map(|led| {
                let c = match self.pressed.get(led) {
                    Some(start) => {
                        let t = now_ms.saturating_sub(*start) as f32 / life as f32;
                        mix(self.echo, self.rest, ease("OUTQUAD", t))
                    }
                    None => self.rest,
                };
                (*led, c)
            })
            .collect()
    }
}

/// One frame of Sound Wave: a spectrum drawn over the keys in `color`. `bands` are 0-1
/// levels, bass first, spread across the keyboard's width; `xy` is each LED's
/// key centre (0-1 across, 0-1 down). With `mirror` the bars grow out from the
/// middle row instead of up from the bottom. `gain` scales the levels.
pub fn sound_wave(
    bands: &[f32],
    leds: &[u8],
    xy: &[[f32; 2]],
    color: Rgb,
    background: Rgb,
    mirror: bool,
    gain: f32,
) -> Vec<(u8, Rgb)> {
    let level_at = |x: f32| -> f32 {
        if bands.is_empty() {
            return 0.0;
        }
        // Linear between band centres, so a wide keyboard has no steps.
        let pos = (x.clamp(0.0, 1.0) * bands.len() as f32 - 0.5).max(0.0);
        let i = (pos as usize).min(bands.len() - 1);
        let j = (i + 1).min(bands.len() - 1);
        let t = pos - i as f32;
        ((bands[i] * (1.0 - t) + bands[j] * t) * gain).min(1.0)
    };
    leds.iter()
        .zip(xy)
        .map(|(led, [x, y])| {
            let level = level_at(*x);
            // How far up the bar this key sits: 0 at its foot, 1 at the top.
            let height = if mirror { (y - 0.5).abs() * 2.0 } else { 1.0 - y };
            // A bar of 0 lights nothing; a bar just reaching a row lights it.
            let lit = level > 0.04 && level >= height - 0.08;
            (*led, if lit { color } else { background })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_wave_draws_bars_from_the_bottom() {
        // Three keys in a column on the left (bass), three on the right.
        let leds = [1, 2, 3, 4, 5, 6];
        let xy = [[0.0, 0.0], [0.0, 0.5], [0.0, 1.0], [1.0, 0.0], [1.0, 0.5], [1.0, 1.0]];
        let (fg, bg) = ([0, 255, 0], [0, 0, 0]);
        // Loud bass, silent treble.
        let f = sound_wave(&[1.0, 0.0], &leds, &xy, fg, bg, false, 1.0);
        assert_eq!(f[2].1, fg, "bottom of the bass bar");
        assert_eq!(f[0].1, fg, "top of the bass bar");
        assert!(f[3..].iter().all(|(_, c)| *c == bg), "treble stays dark");
        // Half height: the middle row lights, the top does not.
        let f = sound_wave(&[0.5, 0.5], &leds, &xy, fg, bg, false, 1.0);
        assert_ne!(f[1].1, bg);
        assert_eq!(f[0].1, bg);
        // Mirrored, a small level lights only the middle row.
        let f = sound_wave(&[0.1, 0.1], &leds, &xy, fg, bg, true, 1.0);
        assert_eq!(f[1].1, fg);
        assert_eq!(f[0].1, bg);
        assert_eq!(f[2].1, bg);
    }

    #[test]
    fn curves_start_and_end_in_place() {
        for c in ["LINEAR", "INOUTQUAD", "INCIRC", "OUTCIRC", "INOUTCUBIC", "OUTINBACK", "OUTINQUAD"] {
            assert!(ease(c, 0.0).abs() < 1e-3, "{c} at 0");
            assert!((ease(c, 1.0) - 1.0).abs() < 1e-3, "{c} at 1");
        }
        assert_eq!(ease("NONE", 0.99), 0.0, "NONE holds the frame");
        assert!((ease("LINEAR", 0.25) - 0.25).abs() < 1e-6);
        // INCIRC starts slowly; OUTCIRC fast.
        assert!(ease("INCIRC", 0.5) < 0.3);
        assert!(ease("OUTCIRC", 0.5) > 0.7);
        // OUTINBACK jumps most of the way, plateaus, then finishes: an out-in.
        assert!(ease("OUTINBACK", 0.2) > 0.35 && ease("OUTINBACK", 0.8) < 0.65);
    }

    #[test]
    fn mix_clamps_overshoot() {
        assert_eq!(mix([0, 0, 0], [200, 100, 50], 0.5), [100, 50, 25]);
        assert_eq!(mix([100, 100, 100], [255, 0, 0], 1.5), [255, 0, 0]);
    }

    #[test]
    fn starlight_twinkles_between_sky_and_star() {
        let leds: Vec<u8> = (0..100).collect();
        let mut s = Starlight::new([255, 255, 255], [0, 0, 40], 50, 1000, Rng::new(7));
        let first = s.step(&leds, 0);
        assert!(first.iter().all(|(_, c)| *c == [0, 0, 40]), "nothing lit before time passes");
        let mut lit_max = 0;
        for t in (40..5000).step_by(40) {
            let frame = s.step(&leds, t);
            let lit = frame.iter().filter(|(_, c)| *c != [0, 0, 40]).count();
            lit_max = lit_max.max(lit);
            assert!(frame.iter().all(|(_, c)| c[2] >= 40), "never darker than the sky");
        }
        assert!(lit_max > 5 && lit_max < 60, "about a quarter of the keys twinkle: {lit_max}");
    }

    #[test]
    fn starlight_works_on_a_single_zone() {
        let mut s = Starlight::new([255, 0, 0], [0, 0, 0], 100, 500, Rng::new(3));
        let lit = (0..400u64).map(|i| s.step(&[0], i * 50)[0].1).filter(|c| c[0] > 0).count();
        assert!(lit > 20, "a one-zone mouse still twinkles: {lit}");
    }

    #[test]
    fn echo_fades_back_to_rest() {
        let mut e = EchoPress::new([255, 0, 0], [0, 0, 255], 1000);
        e.press(4, 0);
        assert_eq!(e.step(&[4, 5], 0), vec![(4, [255, 0, 0]), (5, [0, 0, 255])]);
        let mid = e.step(&[4], 500)[0].1;
        assert!(mid[0] > 0 && mid[0] < 255 && mid[2] > 0);
        assert_eq!(e.step(&[4], 1000)[0].1, [0, 0, 255]);
        assert!(!e.active());
    }
}
