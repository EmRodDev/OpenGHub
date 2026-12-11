//! Key presses read from a keyboard's own HID interface (`/dev/hidraw*`).
//!
//! Echo Press needs every key press. The evdev nodes carry them too, but
//! anything holding `EVIOCGRAB` on them (Steam, a remapper, a VM's input
//! passthrough, OpenGHub's own Game Mode) leaves other readers with nothing,
//! and they need the `input` group. hidraw gets a copy of every input report
//! whatever holds evdev, and OpenGHub's udev rule already opens it for HID++.
//!
//! Report layouts differ between keyboards (a G316 X 98 sends an N-key bitmap,
//! others the boot array of six), so the report descriptor is parsed for its
//! keyboard (usage page 0x07) input fields.

use std::fs::File;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::keymap;

const PAGE_KEYBOARD: u16 = 0x07;

/// One keyboard input field of a report.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub report_id: u8,
    /// Offset into the report, after the id byte.
    pub bit_offset: usize,
    pub size: usize,
    pub count: usize,
    /// A bitmap (one bit or value per usage) rather than an array of usages.
    pub variable: bool,
    pub usage_min: u16,
    pub logical_min: i32,
}

/// The keyboard input fields of a HID report descriptor.
pub fn parse_descriptor(d: &[u8]) -> Vec<Field> {
    let mut fields = Vec::new();
    let (mut page, mut size, mut count, mut id, mut logical_min) = (0u16, 0usize, 0usize, 0u8, 0i32);
    let mut usage_min: Option<u16> = None;
    let mut usages: Vec<u16> = Vec::new();
    // Bits so far, per report id.
    let mut offsets = std::collections::HashMap::<u8, usize>::new();
    let mut i = 0;
    while i < d.len() {
        let prefix = d[i];
        if prefix == 0xfe {
            // Long item: skip it.
            let len = *d.get(i + 1).unwrap_or(&0) as usize;
            i += 3 + len;
            continue;
        }
        let len = match prefix & 0x03 { 3 => 4, n => n as usize };
        let Some(bytes) = d.get(i + 1..i + 1 + len) else { break };
        let mut value: u32 = 0;
        for (k, b) in bytes.iter().enumerate() {
            value |= (*b as u32) << (8 * k);
        }
        let signed = match len {
            1 => value as u8 as i8 as i32,
            2 => value as u16 as i16 as i32,
            _ => value as i32,
        };
        match prefix & 0xfc {
            0x04 => page = value as u16,
            0x14 => logical_min = signed,
            0x74 => size = value as usize,
            0x94 => count = value as usize,
            0x84 => id = value as u8,
            0x08 => usages.push(value as u16),
            0x18 => usage_min = Some(value as u16),
            0x28 => {} // usage maximum: implied by the count
            0x80 | 0x90 | 0xb0 => {
                let offset = offsets.entry(id).or_default();
                // Input items only; outputs (the lock LEDs) and features have
                // their own offsets, kept apart by only counting inputs.
                if prefix & 0xfc == 0x80 {
                    let constant = value & 0x01 != 0;
                    if page == PAGE_KEYBOARD && !constant {
                        fields.push(Field {
                            report_id: id,
                            bit_offset: *offset,
                            size,
                            count,
                            variable: value & 0x02 != 0,
                            usage_min: usage_min.or(usages.first().copied()).unwrap_or(0),
                            logical_min,
                        });
                    }
                    *offset += size * count;
                }
                usages.clear();
                usage_min = None;
            }
            0xa0 | 0xc0 => {
                usages.clear();
                usage_min = None;
            }
            _ => {}
        }
        i += 1 + len;
    }
    fields
}

fn bits(report: &[u8], offset: usize, size: usize) -> Option<u32> {
    let mut v = 0u32;
    for b in 0..size {
        let bit = offset + b;
        let byte = *report.get(bit / 8)?;
        if byte & (1 << (bit % 8)) != 0 {
            v |= 1 << b;
        }
    }
    Some(v)
}

/// The keyboard usages held down in one report (`report` without its id byte).
pub fn pressed(fields: &[Field], report_id: u8, report: &[u8]) -> Vec<u16> {
    let mut down = Vec::new();
    for f in fields.iter().filter(|f| f.report_id == report_id) {
        for n in 0..f.count {
            let Some(v) = bits(report, f.bit_offset + n * f.size, f.size) else { break };
            if f.variable {
                if v != 0 {
                    down.push(f.usage_min + n as u16);
                }
            } else {
                let usage = f.usage_min as i64 + v as i64 - f.logical_min as i64;
                // 0 is "no key", 1-3 are rollover / error codes.
                if usage > 3 {
                    down.push(usage as u16);
                }
            }
        }
    }
    down
}

/// The key code of a keyboard usage, modifiers included.
fn code_for(usage: u16) -> Option<u16> {
    match usage {
        0xe0..=0xe7 => keymap::modifier_codes(1 << (usage - 0xe0)).first().copied(),
        u => u8::try_from(u).ok().and_then(keymap::usage_code),
    }
}

/// Reads key presses from every hidraw interface named like `name` that has
/// keyboard input fields, pushing `(time, key code, down)` as the evdev reader
/// does, until `run` clears. Returns how many it opened.
pub fn spawn_readers(name: &str, run: Arc<AtomicBool>, events: Arc<Mutex<Vec<(Instant, u16, bool)>>>) -> usize {
    let Ok(dir) = std::fs::read_dir("/sys/class/hidraw") else { return 0 };
    let mut opened = 0;
    for entry in dir.flatten() {
        let node = entry.file_name().to_string_lossy().into_owned();
        let uevent = std::fs::read_to_string(entry.path().join("device/uevent")).unwrap_or_default();
        let named = uevent.lines().any(|l| l.strip_prefix("HID_NAME=").is_some_and(|n| n.contains(name)));
        if !named {
            continue;
        }
        let desc = std::fs::read(entry.path().join("device/report_descriptor")).unwrap_or_default();
        let fields = parse_descriptor(&desc);
        if fields.is_empty() {
            continue;
        }
        let Ok(mut file) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(format!("/dev/{node}"))
        else {
            continue;
        };
        opened += 1;
        let run = Arc::clone(&run);
        let events = Arc::clone(&events);
        std::thread::spawn(move || read_loop(&mut file, &fields, &run, &events));
    }
    opened
}

fn read_loop(file: &mut File, fields: &[Field], run: &AtomicBool, events: &Mutex<Vec<(Instant, u16, bool)>>) {
    let numbered = fields.iter().any(|f| f.report_id != 0);
    let mut held: std::collections::HashMap<u8, Vec<u16>> = Default::default();
    let mut buf = [0u8; 64];
    while run.load(Ordering::SeqCst) {
        match file.read(&mut buf) {
            Ok(n) if n > 0 => {
                let (id, report) = if numbered { (buf[0], &buf[1..n]) } else { (0, &buf[..n]) };
                if !fields.iter().any(|f| f.report_id == id) {
                    continue;
                }
                let now = pressed(fields, id, report);
                let before = held.entry(id).or_default();
                let mut ev = events.lock();
                for u in now.iter().filter(|u| !before.contains(u)) {
                    if let Some(code) = code_for(*u) {
                        ev.push((Instant::now(), code, true));
                    }
                }
                for u in before.iter().filter(|u| !now.contains(u)) {
                    if let Some(code) = code_for(*u) {
                        ev.push((Instant::now(), code, false));
                    }
                }
                *before = now;
            }
            _ => std::thread::sleep(Duration::from_millis(3)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The G316 X 98's keyboard interface: modifiers, then an N-key bitmap
    /// of 0x04-0x73, 0x87-0x8b and 0x90-0x92, with the lock-LED output
    /// in between (which must not shift the input offsets).
    const G316: &[u8] = &[
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01,
        0x95, 0x08, 0x81, 0x02, 0x95, 0x05, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03,
        0x91, 0x03, 0x95, 0x70, 0x75, 0x01, 0x05, 0x07, 0x19, 0x04, 0x29, 0x73, 0x81, 0x02, 0x95, 0x05, 0x19, 0x87,
        0x29, 0x8b, 0x81, 0x02, 0x95, 0x03, 0x19, 0x90, 0x29, 0x92, 0x81, 0x02, 0xc0,
    ];

    /// The boot keyboard: modifiers, a reserved byte, six key slots.
    const BOOT: &[u8] = &[
        0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01,
        0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65,
        0x05, 0x07, 0x19, 0x00, 0x29, 0x65, 0x81, 0x00, 0xc0,
    ];

    #[test]
    fn reads_an_nkey_bitmap() {
        let f = parse_descriptor(G316);
        assert_eq!(f.len(), 4);
        // Left shift + A (usage 4, the first bitmap bit) + Q (0x14).
        let mut r = [0u8; 16];
        r[0] = 0x02;
        r[1] = 0x01;
        r[1 + (0x14 - 4) / 8] |= 1 << ((0x14 - 4) % 8);
        assert_eq!(pressed(&f, 0, &r), vec![0xe1, 0x04, 0x14]);
    }

    #[test]
    fn reads_the_boot_array() {
        let f = parse_descriptor(BOOT);
        assert_eq!(pressed(&f, 0, &[0x01, 0, 0x29, 0x04, 0, 0, 0, 0]), vec![0xe0, 0x29, 0x04]);
        // Rollover error codes are not keys.
        assert!(pressed(&f, 0, &[0, 0, 1, 1, 1, 1, 1, 1]).is_empty());
    }

    #[test]
    fn usages_become_key_codes() {
        assert_eq!(code_for(0x29), keymap::usage_code(0x29));
        assert_eq!(code_for(0xe1), keymap::modifier_codes(0x02).first().copied());
        assert_eq!(code_for(0x90), None);
    }
}
