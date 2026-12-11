/**
 * G HUB's keyframe lighting effects (Verticool, Contrastic, Ocean Wave,
 * Lightning, Red White and Blue), turned into OpenGHub animations.
 *
 * G HUB addresses keys by slot and code: `PERKEY_KEYBOARD` codes are HID
 * keyboard usages, `PERKEY_GKEY` the G-key number, `PERKEY_CONSUMER` consumer
 * usages (the media keys), `PERKEY_BRANDING` the logo. The keyboard's per-key
 * lighting wants LED ids instead, in the numbering `keyboards/g915.ts` uses.
 * Each frame lasts `length × speed` ms and eases into the next with its own
 * curve, which the animator plays as is.
 */
import type { Animation, GhubEffect, GhubEffectLibrary } from "./types";

/** Consumer usage → LED id of the media key. */
const CONSUMER_LED: Record<number, number> = {
  0xb5: 0x9d, // next track
  0xb6: 0x9e, // previous track
  0xcd: 0x9b, // play / pause
  0xe2: 0x9c, // mute
};

/** A G HUB slot code → per-key LED id, or null when the keyboard has no such light. */
export function ghubSlotToLed(slot: string, code: number): number | null {
  switch (slot) {
    case "PERKEY_KEYBOARD":
      if (code >= 0xe0 && code <= 0xe7) return code - 0x78;
      if (code >= 0x04 && code <= 0xa4) return code - 3;
      return null;
    case "PERKEY_GKEY":
      return code >= 1 && code <= 9 ? 0xb3 + code : null;
    case "PERKEY_BRANDING":
      return code === 1 ? 0xd2 : null;
    case "PERKEY_CONSUMER":
      return CONSUMER_LED[code] ?? null;
    default:
      // Indicators, and light bars unless the key map claims their slot.
      return null;
  }
}

const CYCLE: Record<string, Animation["cycle"]> = {
  CYCLE: "cycle",
  BOUNCE: "bounce",
  RANDOM: "random",
  REVERSE: "reverse",
};

/** G HUB's speed range, ms per frame-length unit. */
export const GHUB_SPEED = { min: 50, max: 1000 };

/** The library's keyframe effects for one device class, e.g. `KEYBOARD_RGB_PER_KEY`. */
export function keyframeEffects(lib: GhubEffectLibrary | null, deviceClass: string): GhubEffect[] {
  if (!lib) return [];
  const seen = new Set<string>();
  return lib.effects.filter((e) => {
    if (!e.keyframes?.frames.length || !e.deviceSupport.includes(deviceClass) || seen.has(e.name)) return false;
    seen.add(e.name);
    return true;
  });
}

/**
 * Converts a G HUB keyframe effect into an animation for a keyboard whose
 * LEDs are `leds`; keys the keyboard does not have are dropped.
 */
export function toAnimation(effect: GhubEffect, leds: Set<number>, speed?: number, directSlots: string[] = []): Animation {
  const k = effect.keyframes!;
  const ms = Math.round(Math.min(GHUB_SPEED.max, Math.max(GHUB_SPEED.min, speed ?? k.speed)));
  // G HUB falls back to the first frame's curve when a frame names none.
  const fallback = k.frames[0]?.curve ?? "LINEAR";
  const frames = k.frames.map((f) => {
    const keys: Record<string, string> = {};
    for (const [slotCode, hex] of Object.entries(f.keys)) {
      const cut = slotCode.lastIndexOf(":");
      const slot = slotCode.slice(0, cut);
      const code = Number(slotCode.slice(cut + 1));
      // A light bar's codes are its LED ids (G HUB's light_map maps them 1:1).
      const led = directSlots.includes(slot) ? code : ghubSlotToLed(slot, code);
      if (led === null || !leds.has(led) || keys[led] !== undefined) continue;
      keys[led] = hex;
    }
    return { keys, durationMs: Math.max(20, f.length * ms), curve: f.curve ?? fallback };
  });
  return {
    name: effect.name,
    frames,
    cycle: CYCLE[k.direction] ?? "cycle",
    transition: "fade",
    source: effect.id,
    speed: ms,
  };
}
