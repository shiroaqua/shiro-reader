import { useEffect, useState } from "react"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { Copy, Minus, Square, X } from "lucide-react"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"

/** Tracks the current window's maximized state, refreshed on every resize. */
function useWindowMaximized(): readonly [boolean, (value: boolean) => void] {
  const [isMaximized, setIsMaximized] = useState(false)

  useEffect(() => {
    let active = true
    let unlisten: (() => void) | undefined
    const win = getCurrentWindow()

    const syncMaximized = async () => {
      try {
        const max = await win.isMaximized()
        if (active) setIsMaximized(max)
      } catch {
        // Ignore if window state cannot be queried.
      }
    }

    void syncMaximized()
    void win
      .onResized(() => {
        void syncMaximized()
      })
      .then((fn) => {
        if (active) unlisten = fn
        else fn()
      })
      .catch(() => {})

    return () => {
      active = false
      unlisten?.()
    }
  }, [])

  return [isMaximized, setIsMaximized]
}

export interface WindowControlsProps {
  /** Overrides the default close behavior (closing the current window). */
  readonly onClose?: (() => void) | undefined
  readonly className?: string | undefined
}

/** Minimize / maximize-restore / close buttons for undecorated desktop windows. */
export function WindowControls({ onClose, className }: WindowControlsProps) {
  const { t } = useTranslation()
  const [isMaximized, setIsMaximized] = useWindowMaximized()

  const handleMinimize = () => {
    void getCurrentWindow()
      .minimize()
      .catch(() => {})
  }

  const handleToggleMaximize = () => {
    const win = getCurrentWindow()
    void win
      .toggleMaximize()
      .then(async () => {
        setIsMaximized(await win.isMaximized())
      })
      .catch(() => {})
  }

  const handleClose = () => {
    if (onClose) {
      onClose()
    } else {
      void getCurrentWindow()
        .close()
        .catch(() => {})
    }
  }

  return (
    <div className={cn("flex shrink-0 items-center gap-1", className)}>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        aria-label={t("local.window.minimize")}
        onClick={handleMinimize}
      >
        <Minus aria-hidden="true" />
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        aria-label={
          isMaximized ? t("local.window.restore") : t("local.window.maximize")
        }
        onClick={handleToggleMaximize}
      >
        {isMaximized ? (
          <Copy aria-hidden="true" className="size-3.5 -scale-x-100" />
        ) : (
          <Square aria-hidden="true" className="size-3.5" />
        )}
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        aria-label={t("local.window.close")}
        onClick={handleClose}
        className="hover:bg-destructive/15 hover:text-destructive focus-visible:ring-destructive/30"
      >
        <X aria-hidden="true" />
      </Button>
    </div>
  )
}
