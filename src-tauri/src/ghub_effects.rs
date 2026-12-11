//! G HUB's built-in LIGHTSYNC effect library, imported from the user's own
//! installation — nothing from Logitech is bundled.
//!
//! G HUB ships its preset animations as data in `data/lighting/`:
//!
//! - `effect_prefabs.json` lists every effect it offers, its `type` (`SOLID`,
//!   `KEYFRAME`, `STARLIGHT`, `AUDIO_VISUALIZER`, …), the device classes it
//!   supports (`KEYBOARD_RGB_PER_KEY`, `MOUSE_RGB_ZONAL`, …) and, for the
//!   data-driven ones, an `infoPath` into `effects/`.
//! - `effects/<name>.json` holds a `keyframeInfo` for the animations (Verticool,
//!   Contrastic, Ocean Wave, Lightning, Red White and Blue): a `direction`
//!   (`CYCLE` | `BOUNCE` | `RANDOM`), a `speed` in ms per length unit, and
//!   frames, each a `length`, a `curveType` easing towards the next frame, and
//!   per-key colours grouped by slot (`PERKEY_KEYBOARD` = HID keyboard usage,
//!   `PERKEY_GKEY` = G-key number, `PERKEY_CONSUMER` = consumer usage, …).
//!
//! The same files live in a Program Files install (`LGHUB/data/lighting`) and in
//! the `core` depot under ProgramData (`depots/<build>/core/LGHUB/data/lighting`).
//! The import keeps them in OpenGHub's cache as one normalised JSON file; the
//! frontend maps the slot codes onto the keyboard's LED ids.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One frame of a G HUB keyframe animation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Keyframe {
    /// Length in units of the effect's `speed` (ms).
    pub length: u32,
    /// Easing from this frame to the next: `LINEAR`, `NONE` (hold, then cut),
    /// `INCIRC`, `OUTINBACK`, … `None` when the file leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<String>,
    /// `SLOT:code` → `#rrggbb`, e.g. `PERKEY_KEYBOARD:4` (the A key).
    pub keys: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Keyframes {
    /// `CYCLE` | `BOUNCE` | `RANDOM` (`REVERSE` is accepted as well).
    pub direction: String,
    /// Milliseconds per `length` unit; G HUB offers 50–1000.
    pub speed: u32,
    pub frames: Vec<Keyframe>,
}

/// One entry of G HUB's effect list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhubEffect {
    pub id: String,
    pub name: String,
    /// G HUB's effect type: `KEYFRAME`, `STARLIGHT`, `SOLID`, …
    pub kind: String,
    /// Device classes, e.g. `KEYBOARD_RGB_PER_KEY`.
    pub device_support: Vec<String>,
    /// G HUB marks one variant per device class as its default.
    #[serde(default)]
    pub default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframes: Option<Keyframes>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectLibrary {
    /// Where the files were read from.
    pub source: String,
    pub effects: Vec<GhubEffect>,
}

impl EffectLibrary {
    pub fn keyframe_count(&self) -> usize {
        self.effects.iter().filter(|e| e.keyframes.is_some()).count()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Other(String),
}

fn other(s: impl Into<String>) -> Error {
    Error::Other(s.into())
}

/// Parses one `keyframeInfo` object.
pub fn parse_keyframes(info: &Value) -> Option<Keyframes> {
    let map = info.get("keyframeMap")?.as_object()?;
    // Frames are keyed "0", "1", …; order numerically, not lexically.
    let mut indexed: Vec<(u32, &Value)> = map.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v))).collect();
    indexed.sort_by_key(|(i, _)| *i);
    let frames: Vec<Keyframe> = indexed
        .into_iter()
        .map(|(_, f)| {
            let mut keys = BTreeMap::new();
            if let Some(slots) = f.pointer("/lightingSlots/infoMap").and_then(|v| v.as_object()) {
                for (slot, sv) in slots {
                    let Some(codes) = sv.pointer("/perKeyMap/colorCodeMap").and_then(|v| v.as_object()) else { continue };
                    for (code, c) in codes {
                        if let Some(hex) = c.get("hex").and_then(|h| h.as_str()) {
                            keys.insert(format!("{slot}:{code}"), hex.to_ascii_lowercase());
                        }
                    }
                }
            }
            Keyframe {
                length: f.get("length").and_then(|v| v.as_u64()).unwrap_or(1).clamp(1, 100_000) as u32,
                curve: f.get("curveType").and_then(|v| v.as_str()).map(str::to_owned),
                keys,
            }
        })
        .collect();
    if frames.is_empty() {
        return None;
    }
    Some(Keyframes {
        direction: info.get("direction").and_then(|v| v.as_str()).unwrap_or("CYCLE").to_string(),
        speed: info.get("speed").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 10_000) as u32,
        frames,
    })
}

/// Reads `effect_prefabs.json` and every keyframe file it names from a
/// `data/lighting` directory.
pub fn read_dir(lighting: &Path) -> Result<EffectLibrary, Error> {
    let prefabs_path = lighting.join("effect_prefabs.json");
    let text = std::fs::read_to_string(&prefabs_path).map_err(|e| other(format!("{}: {e}", prefabs_path.display())))?;
    let prefabs: Value = serde_json::from_str(&text).map_err(|e| other(format!("effect_prefabs.json is malformed: {e}")))?;
    let list = prefabs.get("list").and_then(|l| l.as_array()).ok_or_else(|| other("effect_prefabs.json has no list"))?;

    let mut effects = Vec::new();
    for p in list {
        let str_of = |k: &str| p.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let (Some(id), Some(name), Some(kind)) = (str_of("id"), str_of("name"), str_of("type")) else { continue };
        let info_path = str_of("infoPath");
        let keyframes = match (&info_path, kind.as_str()) {
            (Some(file), "KEYFRAME") => {
                // Only a bare file name inside effects/ — never a path out of it.
                let safe = Path::new(file).file_name().map(|f| f == file.as_str()).unwrap_or(false);
                let bytes = if safe { std::fs::read(lighting.join("effects").join(file)).ok() } else { None };
                bytes
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                    .and_then(|v| v.get("keyframeInfo").and_then(parse_keyframes))
            }
            _ => None,
        };
        effects.push(GhubEffect {
            id,
            name,
            kind,
            device_support: p
                .get("deviceSupport")
                .and_then(|d| d.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
                .unwrap_or_default(),
            default: p.get("default").and_then(|v| v.as_bool()).unwrap_or(false),
            info_path,
            keyframes,
        });
    }
    if effects.is_empty() {
        return Err(other("effect_prefabs.json lists no effects"));
    }
    Ok(EffectLibrary { source: lighting.display().to_string(), effects })
}

/// Finds G HUB's `data/lighting` folder from whatever the user picked: the
/// folder itself, a Program Files `LGHUB`, or a ProgramData `LGHUB` tree.
pub fn find_lighting_dir(root: &Path) -> Option<PathBuf> {
    let is_lighting = |p: &Path| p.join("effect_prefabs.json").is_file();
    let direct = [
        root.to_path_buf(),
        root.join("lighting"),
        root.join("data/lighting"),
        root.join("LGHUB/data/lighting"),
    ];
    if let Some(p) = direct.into_iter().find(|p| is_lighting(p)) {
        return Some(p);
    }
    // ProgramData: the active build's core depot first, then any build.
    let lghub = if root.join("current.json").is_file() { root.to_path_buf() } else { root.join("LGHUB") };
    let build = std::fs::read_to_string(lghub.join("current.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("buildId").and_then(|b| b.as_str()).map(str::to_owned));
    let depots = lghub.join("depots");
    if let Some(b) = build {
        let p = depots.join(b).join("core/LGHUB/data/lighting");
        if is_lighting(&p) {
            return Some(p);
        }
    }
    std::fs::read_dir(&depots)
        .ok()?
        .flatten()
        .map(|e| e.path().join("core/LGHUB/data/lighting"))
        .find(|p| is_lighting(p))
}

fn cache_file() -> PathBuf {
    crate::depot::cache_dir().join("lighting_effects.json")
}

/// Imports the library found under `root` into OpenGHub's cache.
pub fn import(root: &Path) -> Result<EffectLibrary, Error> {
    let dir = find_lighting_dir(root).ok_or_else(|| {
        other(format!(
            "no G HUB lighting effects under {} — pick the LGHUB folder from Program Files or ProgramData",
            root.display()
        ))
    })?;
    let lib = read_dir(&dir)?;
    let cache = crate::depot::cache_dir();
    std::fs::create_dir_all(&cache).map_err(|e| other(format!("{}: {e}", cache.display())))?;
    let json = serde_json::to_vec(&lib).map_err(|e| other(e.to_string()))?;
    std::fs::write(cache_file(), json).map_err(|e| other(format!("could not cache the effects: {e}")))?;
    Ok(lib)
}

/// The imported library, if any.
pub fn load() -> Option<EffectLibrary> {
    let bytes = std::fs::read(cache_file()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframes_parse_in_numeric_order() {
        let info: Value = serde_json::json!({
            "direction": "BOUNCE",
            "speed": 200,
            "keyframeMap": {
                "10": { "length": 3, "curveType": "NONE", "lightingSlots": { "infoMap": {} } },
                "2": { "length": 8, "lightingSlots": { "infoMap": {
                    "PERKEY_KEYBOARD": { "perKeyMap": { "colorCodeMap": { "4": { "hex": "#FF0000", "tag": "fill" } } } }
                } } }
            }
        });
        let k = parse_keyframes(&info).unwrap();
        assert_eq!(k.direction, "BOUNCE");
        assert_eq!(k.speed, 200);
        assert_eq!(k.frames.len(), 2);
        assert_eq!(k.frames[0].length, 8);
        assert_eq!(k.frames[0].curve, None);
        assert_eq!(k.frames[0].keys["PERKEY_KEYBOARD:4"], "#ff0000");
        assert_eq!(k.frames[1].curve.as_deref(), Some("NONE"));
    }

    #[test]
    fn reads_a_lighting_folder() {
        let dir = std::env::temp_dir().join(format!("openghub-fx-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("effects")).unwrap();
        std::fs::write(
            dir.join("effect_prefabs.json"),
            r#"{"list":[
                {"name":"SOLID","id":"a","type":"SOLID","deviceSupport":["KEYBOARD_RGB_PER_KEY"],"readOnly":true},
                {"name":"Wave","id":"b","type":"KEYFRAME","deviceSupport":["KEYBOARD_RGB_PER_KEY"],"infoPath":"wave.json","default":true},
                {"name":"Evil","id":"c","type":"KEYFRAME","deviceSupport":[],"infoPath":"../secret.json"}
            ]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("effects/wave.json"),
            r#"{"keyframeInfo":{"direction":"CYCLE","speed":100,"keyframeMap":{"0":{"length":5,"curveType":"LINEAR","lightingSlots":{"infoMap":{}}}}}}"#,
        )
        .unwrap();
        assert_eq!(find_lighting_dir(&dir).as_deref(), Some(dir.as_path()));
        let lib = read_dir(&dir).unwrap();
        assert_eq!(lib.effects.len(), 3);
        assert_eq!(lib.keyframe_count(), 1);
        assert!(lib.effects[1].default);
        assert!(lib.effects[2].keyframes.is_none(), "paths outside effects/ are not followed");
        std::fs::remove_dir_all(&dir).ok();
    }
}
