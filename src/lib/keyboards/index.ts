/**
 * The keyboards OpenGHub has drawn maps for, looked up by product id. A map
 * is what per-key lighting (Freestyle, animations, Starlight, Echo Press) and
 * Game Mode's key picker need.
 */
import { G915_IDS, G915_KEYS, G915_SIZE, type Key } from "./g915";
import { G316_BAR_SLOT, G316_IDS, G316_KEYS, G316_SIZE } from "./g316";

export interface KeyMap {
  keys: Key[];
  size: { w: number; h: number };
  /** G HUB slots whose codes are this keyboard's LED ids as they are (light bars). */
  directSlots?: string[];
}

const MAPS: { ids: number[]; map: KeyMap }[] = [
  { ids: G915_IDS, map: { keys: G915_KEYS, size: G915_SIZE } },
  { ids: G316_IDS, map: { keys: G316_KEYS, size: G316_SIZE, directSlots: [G316_BAR_SLOT] } },
];

export function keyMapFor(productIds: number[]): KeyMap | null {
  return MAPS.find((m) => productIds.some((id) => m.ids.includes(id)))?.map ?? null;
}
