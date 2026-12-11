# Lighting and artwork

Per-zone LIGHTSYNC, the software effects, and where the device renders and zone geometry come from.

## Per-zone lighting

Devices expose their zones through `getZoneInfo`, including a *location* code that OpenGHub
turns into the tab names G HUB uses — a G502 reports `0x0001` and `0x0002`, shown as **PRIMARY**
and **LOGO**. Each zone keeps its own effect and colour in the profile, and "sync lighting
zones" copies the active one across.

## Screen sampler and audio visualizer

G HUB's two software effects run in `src-tauri/src/lightsync.rs`. A source produces a colour
per zone ~20 times a second, and each is pushed as a *fixed* colour with `persist = false` —
RAM only, so the flash is untouched and the device falls back to its stored effect when the
app stops. Writes are skipped when the colour barely changed, so a static screen costs nothing.

- **Screen** — the desktop portal's ScreenCast (`ashpd`) provides a PipeWire stream; the
  portal asks once which monitor to share and hands back a restore token that is kept in the
  settings, so it never asks again. A `gst-launch-1.0 pipewiresrc … videoscale` helper turns
  the stream into 64×36 RGB thumbnails on a pipe (no PipeWire headers needed at build time), and
  each zone averages the region it is mapped to — drag the region on the Lighting page, or pick
  Full / Left / Right / Top / Bottom / Centre.
- **Audio** — `parec --device=@DEFAULT_MONITOR@` records whatever plays on the default output;
  a 1024-point FFT with a Hann window gives RMS and three bands (40–250 / 250–2000 /
  2000–9000 Hz), each with its own peak-following gain so quiet and loud sources both use the
  whole range. The zone colour is the bass / mids / treble colours blended by band energy and
  dimmed by level.

Both need the helpers on `PATH` (`gst-launch-1.0` with the pipewire plugin, `parec`); a missing
one shows up as a message under the effect. `cargo run --example lightsync -- audio|screen`
exercises the sources on their own.

## Lighting notes

Two things about `0x8070` that cost real debugging time:

- Byte 1 of `setZoneEffect` is the **zone-local effect index**, not the global effect id. A
  G502 advertises ids `0x00, 0x01, 0x03, 0x0a` at indices `0..=3` and accepts only `0..=3`.
  Sending the id `0x0a` gets "invalid argument"; sending `0x03` quietly selects index 3
  (breathing) instead of cycle. OpenGHub reads each zone's effect list and translates.
- A device running its **onboard profile owns its own LEDs** — `0x8070` writes are accepted and
  then ignored. OpenGHub switches to host mode via `0x8100` first, as G HUB does. Use
  `cargo run --example lighting` to dump what a zone actually supports.

## 0x8071 RGB Effects

Newer devices (G502 X, G915) have only `0x8071`. It describes zones and effects through one
`getInfo` function (`[zone|0xff, effect|0xff, 0]`; the zone reply carries its location one byte
later than 0x8070's) and sets them with `setRgbClusterEffect`, whose payload matches
`setZoneEffect`. Verified on a G502 X PLUS and a G915, wired and over LIGHTSPEED:

- The trailing byte must be `1`. With `0` the write is acknowledged and nothing changes.
- A fixed colour also wants ramp byte `0x02`.
- The host takes the LEDs with `manageSwControl` (fn 5) `[1, 3, events]`. Over LIGHTSPEED the
  events byte matters: the G502 X obeys only `5` (OpenRGB's generic value), the G915 only `7`
  (OpenRGB's G915 value). Keyboards are told apart by `0x8040`.
- With power management handed over, a wireless G915 sat in `rgbPowerMode` (fn 8) 2 and lit only
  its logo; mode 1 lights everything. Its `0x8040` brightness also came up as 0.
- A G915 needs host mode (`0x8100`) for any of this to show.
- Keyboard-only effects: colour wave (`0x04`, period split low/high around a direction byte and an
  intensity) and ripple (`0x0b`, colour and a 2–200 ms rate). Only the horizontal wave direction
  (`1`) is confirmed so far.

### Saturation effects and device-level effects (G316 X 98)

The G316 X 98 (`c36b`) has `0x8071` and `0x8081`, with zone 0 "Primary" (the keys) and zone 1
"Combined" (a 30-LED light bar). Its keys take G915-numbered LED ids; the bar's LEDs are ids
160–179 then 212–221, left to right, which G HUB calls `PERKEY_COSMETIC_3` (verified on the
hardware). `keyboards/g316.ts` draws both, so the per-key effects and G HUB's animations light
all 125 LEDs. Instead of the classic cycle, wave and ripple it offers forms
with a saturation byte: `0x15` cycle, `0x16` wave and `0x17` ripple (zone 0 only). G HUB calls
them COLOR_CYCLE_S, COLORWAVE_S and RIPPLE_S. Their unions match Solaar's table:

| Effect | Union (10 bytes) |
|---|---|
| `0x15` cycle | `[_, sat, _, _, _, _, period_hi, period_lo, intensity, _]` |
| `0x16` wave | as cycle, plus `direction` at byte 9 |
| `0x17` ripple | `[r, g, b, sat, _, _, period_hi, period_lo, _, _]` |

`write_lighting` falls back to the saturation form, at saturation 255, when a zone lacks the
classic id, so Cycle, Colour wave and Ripple work without new UI.

The keyboard also lists *device-level* effects, set on cluster `0xff` and read with
`getInfo [0xff, i, 0]`: `0x0c 0x13 0x16 0x17 0x18 0x19`. USB captures of G HUB show it sets
the wave and the ripple there, once, rather than per zone:

```
wave:   setRgbClusterEffect [0xff, 2, 00 ff 00 00 00 00 13 88 64 01, 1]   sat 255, 5000 ms, dir 1
ripple: setRgbClusterEffect [0xff, 3, 88 88 88 ff 00 00 00 14 00 00, 1]   #888888, sat 255, 20
```

Set per zone instead, the wave on the keys makes a few keys (Esc, Q, A) flash other colours,
and the ripple does not look like G HUB's. So `write_lighting` sends a wave or a ripple to
`0xff` whenever the device lists it there; cycle stays per zone, as G HUB sends it. On this
keyboard the ripple's colour is the background: the keyboard rests in it and the ripples run
over it, so the UI labels it "Background" for zones with `0x17`, and Ripple starts at G HUB's
period of 20.

Other observations: G HUB takes software control with `[1, 3, 3]`. Handing control back
(`[1, 0, 0]`) returns the keyboard to its firmware default (a centred blue/pink wave), and
effect writes are then refused with error 5. `0x0c 0x13 0x18 0x19` are not decoded yet.
`cargo run --example rgbeffects` dumps any `0x8071` device's zone and effect table.

## Per-key lighting, animations and command lighting

`0x8081` sets individual keys: fn 1 takes up to four `[led, r, g, b]`, fn 6 one colour and up to
13 LED ids, both `0xff`-terminated when shorter; fn 7 commits. The cluster effects are switched
off first. LED ids on the G915 are `usage − 3` for ordinary keys, `usage − 0x78` for modifiers,
`0xb3 + n` for G-keys, `0xd2` for the logo, and their own codes for the media keys — the
numbering OpenRGB documents. `src/lib/keyboards/g915.ts` is OpenGHub's own drawn ISO map.

- **Freestyle** paints keys on that map; the colours live in the profile (`perKey`).
- **Animations** are Freestyle frames played by `animation.rs`: per frame duration, fade or cut,
  cycle / reverse / bounce / random. After the first frame only changed keys are written, which
  keeps a wireless keyboard responsive.
- **Command lighting** lights a game's command keys (from the application database's keystrokes)
  in their group colours; each group's colour can be overridden or set to none.

Every profile's lighting is written on profile switch, not only its software effects.

## Starlight, Echo Press and Sound wave

Three more software effects. On a drawn keyboard they run key by key in `animation.rs`, like
an animation. The maths, free of device code, is in `lightfx.rs`.

- **Starlight** (G HUB's, with its ranges: star and sky colours, star count 5–100, speed
  100–10000 ms). Random keys twinkle from the sky colour to the star colour and back. On a
  device without a drawn map, each lighting zone twinkles on its own, streamed like the
  screen sampler.
- **Echo Press** (G HUB's: echo and background colours, fade 1000–10000 ms). A pressed key
  flashes and fades back. The presses come from the keyboard's own HID interface
  (`hidkeys.rs`): the report descriptor is parsed for its keyboard fields, so N-key bitmaps and
  the boot array both work. hidraw gets every report even while another program (Steam, a
  remapper, a VM) holds an `EVIOCGRAB` on the evdev nodes, and OpenGHub's udev rule already
  opens it, so no `input` group is needed. Keyboards behind a receiver have no hidraw node of
  their own name and fall back to the evdev nodes.
- **Sound wave** (OpenGHub's own): the spectrum of what is playing, like a media player's
  visualiser. Each column of keys is a frequency band, bass on the left. The bars rise from
  the bottom row, or out from the middle with *Mirrored*, in one colour over a background (black
  by default). It shares the audio visualizer's `parec` capture, split into 24 log-spaced bands
  from 40 Hz to 10 kHz under one shared gain, so the spectrum keeps its shape. The UI sends each
  LED's key centre from the drawn map, so any drawn keyboard can show it.

## G HUB's own effects

G HUB keeps its effect list as data, in `data/lighting/` of a Program Files install and in the
`core` depot under ProgramData (`depots/<build>/core/LGHUB/data/lighting`):

- `effect_prefabs.json` lists all 50 effects of G HUB build 894860, each with a `type` and the
  device classes it supports (`KEYBOARD_RGB_PER_KEY`, `MOUSE_RGB_ZONAL`, …).
- The `KEYFRAME` ones point at `effects/<name>.json`. Each has a `direction` (`CYCLE`, `BOUNCE`,
  `RANDOM`), a `speed` in ms, and frames. A frame has a `length`, a `curveType`, and colours by
  slot and code. Slots are `PERKEY_KEYBOARD` (HID usage), `PERKEY_GKEY` (G-key number),
  `PERKEY_CONSUMER` (consumer usage: the media keys), `PERKEY_BRANDING` (logo),
  `PERKEY_INDICATOR`, and `PERKEY_COSMETIC*` light bars.
- Timing comes from G HUB's preview code. A frame lasts `length × speed` ms and eases into the
  next frame on its own curve. The curves are CSS cubic-béziers (`INCIRC` =
  `cubic-bezier(0.55, 0, 1, 0.45)`, `OUTINBACK` = `cubic-bezier(.25, 1.3, .75, -.3)`, …).
  `NONE` holds the frame and then cuts, which is how Lightning holds the dark for 2.5 s
  before each flash.

**Settings → Import from G HUB folder** imports them with the artwork, and **LIGHTSYNC →
Animation → Import G HUB animations** accepts a Program Files folder too. `ghub_effects.rs`
caches the library in `~/.local/share/openghub/ghub/lighting_effects.json`. `ghub-effects.ts`
turns an effect into an ordinary animation for the keyboard's LED ids, and it appears in the
effect list under *G HUB animations*, with G HUB's 50–1000 ms speed slider. As with the
artwork, nothing from Logitech is bundled.

Keyboard variants of the five animations cover every LED of the G915. Light bars and lock
indicators have no per-key LED there and are dropped. G HUB has variants for per-key mice,
headsets, microphones and lights too, and the library keeps them, but OpenGHub plays per-key
frames on keyboards only.

G HUB's *signature* effects (`SMOOTH_STAR`, `SMOOTH_WAVE`, `PULSAR_POINT`, `G_3_SERIES`, `NEON`,
`OUTER_SPACE`, `REMIND_ME_OF`, `G_TIDE`) are different. Newer keyboards such as the G316 run
them in firmware, with two colours, a period and an intensity
(`firmwareLightingSettings.dualColorParams` in the device depot's `defaults_override.json`).
The HID++ effect id behind each one is in neither the data nor the frontend, so they wait for
someone with such a keyboard to capture it.

## Where G HUB's artwork really comes from

Reverse-engineered from a G HUB 39.1 `C:\ProgramData\LGHUB` tree, a Wireshark capture of a
first start, and cross-checked against the device's own HID++ replies. The whole chain:

1. **The depository** — `ProgramData\LGHUB\current.json` — lists every depot of a build
   (757 in build 824196, 322 of them devices) with a stable UUID URL, a SHA-256 `mac`, a size
   and an RSA signature:
   ```
   https://updates.ghub.logitechg.com/depots/<uuid>/<name>.depot
   ```
   This file is the one gated piece: it arrives via a bootstrap on `util.logitech.io`, which
   refuses plain requests. OpenGHub therefore imports it from an existing installation.
2. **Device depots are public and unencrypted.** Their `cipherSuite`/`iv`/`key` are empty;
   only some application depots are encrypted. `curl` on the URL above returns the same bytes
   G HUB has on disk — verified byte-for-byte.
3. **The `.depot` container** is `magic 10 01 17 20 | json_len (u32 LE) | json | [len (u32 LE) | bytes]*`,
   the JSON naming files in order. No compression. `src-tauri/src/depot.rs` unpacks it.
4. **The device database** — `depots/<build>/core/data/devices/devices_NNNN.json` — maps
   `046d_<pid>` to a `modelId` (`g502_wireless`), its depot, display name, thumbnail and
   lighting `typeMap` (`ZONE_PRIMARY → PRIMARY`, `ZONE_BRANDING → LOGO`). Files beginning
   `21 05 21 20` are encrypted, presumably unannounced hardware, and are skipped.
5. **`metadata.json` inside a device depot** gives, in image pixels, a **rectangle per
   lighting zone** and a **marker + label position per button**, for a front and a side view.
   That is exactly what G HUB draws — and it matches what the device reports over HID++
   (`0x0003` model ids, `0x8070` zone locations) in every field checked.

**Settings → G HUB data → "Import from G HUB folder"** reads such a tree, writes each device's
`<pid>.png`, `<pid>-side.png`, `<pid>-thumb.png` and `<pid>.layout.json` into the artwork
directory, and caches the depository. From then on any device OpenGHub sees for the first
time is fetched from Logitech's CDN automatically (SHA-256 verified), the way G HUB does —
switchable off with "Fetch artwork automatically". `cargo run --example ghubimport` does the
same from the command line.

Nothing from Logitech is bundled in this repository. The user supplies the depository from
their own installation; OpenGHub then does what the official client does.

## Zone positions without a depot

**A device cannot tell you where its zones are.** This was confirmed against G HUB's own
device schema, recovered from the protobuf descriptors embedded in `lghub_agent.exe`:

```protobuf
message MaskedZone {
  string id = 1;
  repeated string slot_ids = 2;
  string display_icon_key = 3;   // tab icon, suffixed `_on` / `_off`
  string render_icon_key = 4;    // image composited over the device render
  bool enabled = 5;
}
MaskedZones maskable_zones = 6;  // in Capabilities
```

No coordinates anywhere: each zone points at an **image**, resolved through
`manifest.Resource { key, src }` to a file in a per-device depot the app downloads at runtime.
The frontend then uses that image as a CSS mask (`-webkit-mask: url(...) no-repeat center` with
`mask-size: contain`) and fills it with the live colour.

OpenGHub supports the same thing: drop `<product-id>-zone<N>.png` next to the base render and
its alpha channel is used as a mask, giving pixel-accurate lighting. Without a mask it falls
back to a positioned glow: `getZoneInfo` returns a *location code* —
`0x0001` "Primary", `0x0002` "Logo" — which is semantic, not positional, and what it means
physically differs per model: a G502's Primary zone is the DPI indicator on its left flank, and
it has no scroll-wheel lighting at all. G HUB only knows because Logitech ships per-device
asset packs with zone masks.

So the position is data, resolved in layers (`src/lib/zones.ts`, `DeviceArt.svelte`):

0. **an imported depot layout** (`<pid>.layout.json`) — G HUB's own rectangles, exact;
1. **a per-zone mask image**, if one exists;
2. **the user's dragged position** for that device, stored in the profile;
3. **a per-product entry**, keyed by product id;
4. **a category fallback**, deliberately vague rather than claiming a component the device may
   not have.

Layers 2–4 are approximations, and the artwork being user-supplied makes that unavoidable: a
different photo of the same mouse puts everything somewhere else. **LIGHTSYNC → "Position zones on artwork"**
turns on drag handles, and **"Identify"** lights one zone at a time on the real device so you
can see which tab is which light.

The glow itself is composited over the photo with `mix-blend-mode: screen`, one blob per lit
zone, so light is added rather than painted over the product.

## Device artwork

**No product images ship with OpenGHub.** Logitech's renders are their copyright, so bundling
them in this repository would be redistributing someone else's work. Devices are drawn as
inline SVG per category (mouse, keyboard, headset, light, microphone, …), and RGB state is
rendered live onto the drawing so the LIGHTSYNC page previews what the device will look like.

If you want the real renders on your own machine, OpenGHub loads them at runtime from:

```
$XDG_DATA_HOME/openghub/devices/<product-id>.png     e.g. c08d.png
```

Anything found there replaces the drawing on that device's card; anything missing falls back
to the SVG, and a file that fails to decode falls back too. `webp`, `jpg` and `jpeg` work as
well, and `046d_c08d.png` is accepted alongside the bare form.

```sh
./scripts/fetch-artwork.sh          # every Logitech device attached to this machine
./scripts/fetch-artwork.sh c08d     # a specific product id
```

The script pulls transparent PNGs from Logitech's own CDN (`resource.logitechg.com`, which
takes Cloudinary-style size parameters) into your data directory — the same thing you could do
by right-clicking the image on logitechg.com. The files stay on your machine.

It reads product ids from `/sys/class/hidraw/*/device/uevent` rather than `lsusb`, because a
device behind a Unifying/LIGHTSPEED receiver reports the *receiver's* id on the USB bus and its
own id only at the HID layer. For the same reason OpenGHub identifies devices by the `modelId`
from feature `0x0003` rather than the address's product id — a G502 on a LIGHTSPEED receiver
reports `0xc539` (the dongle) at the USB level but `407f c08d` as its own ids, and artwork is
matched against any of them. For anything not in the script's table, save a PNG named after
the product id by hand; **Settings → Device artwork** shows the exact path.

Photos cannot light up, so when a device has RGB state the colour is rendered as a backlight
glow behind the image instead.
