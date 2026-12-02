import { platform } from "@tauri-apps/plugin-os"

/**
 * Returns true when running on Android via Tauri's OS API.
 * Desktop environments (Windows / macOS / Linux) return false regardless of window width.
 */
export function isMobilePlatform(): boolean {
  try {
    const current = platform()
    return current === "android"
  } catch {
    return false
  }
}
