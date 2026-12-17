// The notification chimes (assets/sounds, made by scripts/gen-sounds.py),
// loaded once on first use and played at Settings ▸ Notifications ▸ volume.
// Where nothing plays sound, playing is a no-op.

import { Sound as Player } from "nsh";
import attention from "../../assets/sounds/attention.wav";
import error from "../../assets/sounds/error.wav";
import loading from "../../assets/sounds/loading.wav";
import ready from "../../assets/sounds/ready.wav";
import success from "../../assets/sounds/success.wav";
import tap from "../../assets/sounds/tap.wav";
import warning from "../../assets/sounds/warning.wav";
import { settings, type Sound } from "./settings";

const SOURCES: Record<Sound, string> = { attention, warning, error, success, ready, loading, tap };

export const SOUND_OPTIONS: { value: Sound; label: string }[] = [
  { value: "ready", label: "Chime" },
  { value: "success", label: "Success" },
  { value: "attention", label: "Attention" },
  { value: "warning", label: "Warning" },
  { value: "error", label: "Error" },
  { value: "loading", label: "Soft" },
  { value: "tap", label: "Tap" },
];

const loaded = new Map<Sound, Promise<Player | null>>();

function load(sound: Sound): Promise<Player | null> {
  let p = loaded.get(sound);
  if (!p) {
    p = Player.load(SOURCES[sound]).catch(() => null);
    loaded.set(sound, p);
  }
  return p;
}

/** Whether `playSound` makes a sound (Play sounds on, volume above 0). */
export function willPlay(): boolean {
  const s = settings();
  return s.playSounds && s.soundVolume > 0;
}

/** Plays `sound` when Settings ▸ Notifications ▸ Play sounds is on (or
 * always, with `force`, for the settings' preview). */
export async function playSound(sound: Sound, force = false) {
  if (!force && !willPlay()) return;
  const volume = Math.min(1, Math.max(0, settings().soundVolume));
  if (volume === 0) return;
  const player = await load(sound);
  try {
    player?.play({ volume });
  } catch {
    // Freed or out of range: stay quiet.
  }
}
