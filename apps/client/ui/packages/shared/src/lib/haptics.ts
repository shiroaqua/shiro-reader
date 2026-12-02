import { tauriBridge } from "@shiro/ui-shared/api/tauri-bridge"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"

/**
 * Triggers a short tactile vibration when a long-press action activates on
 * Android via the native Tauri haptic bridge.
 */
export function triggerLongPressHaptic(): void {
  if (!isMobilePlatform()) return
  void tauriBridge.triggerLongPressHaptic().catch(() => {
    // Best-effort feedback; never interrupt the UI or show an error toast.
  })
}
