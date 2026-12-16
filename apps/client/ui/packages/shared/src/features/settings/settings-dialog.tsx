import { useEffect, useId, useState, type FormEvent } from "react"
import {
  AlertCircle,
  AlertTriangle,
  ArrowLeftRight,
  Check,
  Cloud,
  FolderOpen,
  LoaderCircle,
  LogOut,
  Power,
  RefreshCw,
} from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import { Alert, AlertDescription } from "@shiro/ui-shared/components/ui/alert"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@shiro/ui-shared/components/ui/dialog"
import { Field, Label } from "@shiro/ui-shared/components/ui/label"
import {
  ToggleGroup,
  type ToggleGroupOption,
} from "@shiro/ui-shared/components/ui/toggle-group"
import { useAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { useTranslation, type Locale } from "@shiro/ui-shared/lib/i18n"
import { APP_THEME_LABEL_KEYS, APP_THEMES, type AppTheme } from "@shiro/ui-shared/lib/theme"
import type {
  ConflictInboxItem,
  ServerDiscoveryInfo,
  SyncConnectionState,
  UUID,
  WorkspaceBindingInfo,
} from "@shiro/ui-shared/lib/types"
import { useConflictInbox } from "@shiro/ui-shared/region"
import { cn } from "cn"

export type SettingsSection = "general" | "sync" | "conflicts"

type SyncBusyAction = "discover" | "bind" | "sync" | "switch" | "logout" | null
type SyncConfirmAction = "switch_local" | "logout"
type SyncNoticeKey = "local.sync.server.switched_local" | "local.sync.workspace.switched"

const LOCALE_OPTIONS: readonly ToggleGroupOption<Locale>[] = [
  { value: "zh", label: "简体中文" },
  { value: "en", label: "English" },
]

const INPUT_CLASS =
  "rounded-lg border border-input bg-background px-3 py-1.5 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"

function interpolate(
  template: string,
  params: Readonly<Record<string, string | number>>
): string {
  return template.replace(/\{(\w+)\}/g, (match, key: string) =>
    Object.prototype.hasOwnProperty.call(params, key) ? String(params[key]) : match
  )
}

function getSyncStatusLabelKey(connection: SyncConnectionState) {
  switch (connection.state) {
    case "offline_local_only":
      return "local.sync.status.offline_local_only" as const
    case "connecting":
      return "local.sync.status.connecting" as const
    case "authenticating":
      return "local.sync.status.authenticating" as const
    case "catching_up":
      return "local.sync.status.catching_up" as const
    case "local_rebasing":
      return "local.sync.status.local_rebasing" as const
    case "online_full_duplex":
      return connection.clock_drift_paused
        ? ("local.sync.clock_drift_paused" as const)
        : ("local.sync.status.online_full_duplex" as const)
  }
}

function formatConflictTime(detectedAt: string, locale: Locale): string {
  const numeric = Number(detectedAt)
  if (Number.isFinite(numeric) && numeric > 0) {
    const date = new Date(numeric < 1_000_000_000_000 ? numeric * 1000 : numeric)
    if (!Number.isNaN(date.getTime())) {
      return new Intl.DateTimeFormat(locale === "zh" ? "zh-CN" : "en-US", {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(date)
    }
  }
  const parsed = new Date(detectedAt)
  if (!Number.isNaN(parsed.getTime())) {
    return new Intl.DateTimeFormat(locale === "zh" ? "zh-CN" : "en-US", {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(parsed)
  }
  return detectedAt.trim().length > 0 ? detectedAt : "—"
}

function getWorkspaceKey(binding: WorkspaceBindingInfo): string {
  return binding.mode === "unbound_local"
    ? "unbound_local"
    : `${binding.server_id}:${binding.user_id}:${binding.server_url}`
}

export function SettingsDialog({
  open,
  onOpenChange,
  initialSection,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  initialSection?: SettingsSection | undefined
}) {
  const { bootstrap } = useAppRuntime()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-lg">
        {open && bootstrap && (
          <SettingsForm
            key={bootstrap.configuredLibraryRoot}
            initialSection={initialSection ?? "general"}
            onClose={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function SettingsForm({
  initialSection,
  onClose,
}: {
  initialSection: SettingsSection
  onClose: () => void
}) {
  const { t, locale } = useTranslation()
  const {
    bootstrap,
    workspaceBinding,
    conflictInboxCount,
    changeLocale,
    changeTheme,
    updateSettings,
    pickLibraryDir,
    exitApp,
  } = useAppRuntime()
  const liveConflicts = useConflictInbox()
  const themeLabelId = useId()
  const localeLabelId = useId()

  const [sectionState, setSectionState] = useState<{
    readonly initial: SettingsSection
    readonly active: SettingsSection
  }>({ initial: initialSection, active: initialSection })
  if (sectionState.initial !== initialSection) {
    setSectionState({ initial: initialSection, active: initialSection })
  }
  const activeSection = sectionState.active
  const setActiveSection = (next: SettingsSection) => {
    setSectionState((prev) => ({ ...prev, active: next }))
  }
  const [libraryRootDraft, setLibraryRootDraft] = useState(
    bootstrap?.configuredLibraryRoot ?? ""
  )
  const [saving, setSaving] = useState(false)
  const workspaceKey = getWorkspaceKey(workspaceBinding)
  const [conflictState, setConflictState] = useState<{
    readonly workspaceKey: string
    readonly liveSynced: boolean
    readonly prevLive: readonly ConflictInboxItem[]
    readonly loaded: readonly ConflictInboxItem[] | null
    readonly dismissedIds: ReadonlySet<UUID>
  }>(() => ({
    workspaceKey,
    liveSynced: liveConflicts.length > 0,
    prevLive: liveConflicts,
    loaded: null,
    dismissedIds: new Set(),
  }))

  if (conflictState.workspaceKey !== workspaceKey) {
    setConflictState({
      workspaceKey,
      liveSynced: liveConflicts.length > 0,
      prevLive: liveConflicts,
      loaded: null,
      dismissedIds: new Set(),
    })
  } else if (conflictState.prevLive !== liveConflicts) {
    setConflictState((prev) => ({
      ...prev,
      liveSynced: true,
      prevLive: liveConflicts,
      loaded: null,
    }))
  }

  useEffect(() => {
    if (
      activeSection !== "conflicts" ||
      conflictState.liveSynced ||
      conflictInboxCount <= 0 ||
      conflictState.loaded !== null
    ) {
      return
    }
    let active = true
    void library.conflictInbox
      .list()
      .then((items) => {
        if (active) {
          setConflictState((prev) =>
            prev.workspaceKey === workspaceKey && !prev.liveSynced
              ? { ...prev, loaded: items }
              : prev
          )
        }
      })
      .catch(() => {
        // Host emits localized error event.
      })
    return () => {
      active = false
    }
  }, [
    activeSection,
    conflictState.liveSynced,
    conflictState.loaded,
    conflictInboxCount,
    workspaceKey,
  ])

  if (!bootstrap) return null

  const isMobile = isMobilePlatform()
  const showCloseButton = !isMobile
  const canPickDir = bootstrap.canPickLibraryDir
  const showFooter =
    activeSection === "general" ? showCloseButton || canPickDir : showCloseButton
  const isDirty =
    canPickDir && libraryRootDraft.trim() !== bootstrap.configuredLibraryRoot

  const visibleConflicts = (
    conflictState.liveSynced ? liveConflicts : (conflictState.loaded ?? [])
  ).filter((item) => !conflictState.dismissedIds.has(item.commandId))
  const badgeConflictCount =
    conflictState.liveSynced || conflictState.loaded !== null
      ? visibleConflicts.length
      : Math.max(0, conflictInboxCount - conflictState.dismissedIds.size)

  const handleLocale = async (nextLocale: Locale) => {
    try {
      await changeLocale(nextLocale)
    } catch {
      // Host emits localized error event.
    }
  }

  const handleTheme = async (nextTheme: AppTheme) => {
    if (nextTheme === bootstrap.theme) return
    try {
      await changeTheme(nextTheme)
    } catch {
      // Host emits localized error event.
    }
  }

  const handlePickDir = async () => {
    try {
      const picked = await pickLibraryDir()
      if (picked) setLibraryRootDraft(picked)
    } catch {
      // Host emits localized error event.
    }
  }

  const handleSave = async () => {
    if (saving || !canPickDir) return
    setSaving(true)
    try {
      await updateSettings({
        locale: null,
        localLibraryRoot:
          libraryRootDraft.trim() === bootstrap.defaultLibraryRoot
            ? ""
            : libraryRootDraft.trim(),
      })
    } catch {
      // Host emits localized error event; preserve user drafts.
    } finally {
      setSaving(false)
    }
  }

  const tabs: readonly (readonly [SettingsSection, string])[] = [
    ["general", t("local.sync.workspace.local_only")],
    ["sync", t("local.sync.workspace.title")],
    ["conflicts", t("local.conflict_inbox.title")],
  ]

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("local.settings.title")}</DialogTitle>
      </DialogHeader>

      <div className="flex flex-col gap-5 py-1">
        <div
          role="tablist"
          aria-label={t("local.settings.title")}
          className="grid grid-cols-3 gap-1 rounded-lg bg-muted p-1"
        >
          {tabs.map(([section, label]) => {
            const selected = activeSection === section
            return (
              <Button
                key={section}
                type="button"
                role="tab"
                size="xs"
                variant={selected ? "secondary" : "ghost"}
                aria-selected={selected}
                data-section={section}
                onClick={() => setActiveSection(section)}
                className={cn(
                  "min-w-0 justify-center gap-1.5",
                  selected
                    ? "bg-background font-medium text-foreground"
                    : "text-muted-foreground"
                )}
              >
                <span className="truncate">{label}</span>
                {section === "conflicts" && badgeConflictCount > 0 && (
                  <span className="inline-flex min-w-4 items-center justify-center rounded-full bg-destructive/15 px-1 text-2xs font-semibold text-destructive">
                    {badgeConflictCount}
                  </span>
                )}
              </Button>
            )
          })}
        </div>

        {bootstrap.pendingRestart && (
          <Alert>
            <AlertCircle />
            <AlertDescription className="flex flex-wrap items-center justify-between gap-2">
              <span>{t("local.settings.pending_restart")}</span>
              <Button type="button" size="xs" variant="secondary" onClick={() => void exitApp()}>
                <Power />
                {t("local.settings.exit_to_restart")}
              </Button>
            </AlertDescription>
          </Alert>
        )}

        {activeSection === "general" && (
          <>
            <Field>
              <span id={localeLabelId} className="text-sm font-medium">
                {t("local.settings.language")}
              </span>
              <ToggleGroup<Locale>
                aria-labelledby={localeLabelId}
                value={locale}
                onValueChange={(next) => void handleLocale(next)}
                options={LOCALE_OPTIONS}
                size="default"
              />
            </Field>

            <Field>
              <span id={themeLabelId} className="text-sm font-medium">
                {t("local.settings.theme")}
              </span>
              <div
                role="radiogroup"
                aria-labelledby={themeLabelId}
                className="grid grid-cols-5 gap-1"
              >
                {APP_THEMES.map((option) => {
                  const selected = option === bootstrap.theme
                  return (
                    <Button
                      key={option}
                      type="button"
                      variant="ghost"
                      role="radio"
                      aria-checked={selected}
                      data-theme={option}
                      disabled={saving}
                      onClick={() => void handleTheme(option)}
                      className="h-auto min-w-0 flex-col gap-1.5 px-1 py-2 text-xs font-normal"
                    >
                      <span
                        aria-hidden="true"
                        className={cn(
                          "flex size-8 items-center justify-center rounded-full bg-primary text-primary-foreground transition-shadow",
                          selected && "ring-2 ring-primary ring-offset-2 ring-offset-popover"
                        )}
                      >
                        {selected && <Check className="size-4" />}
                      </span>
                      <span
                        className={cn(
                          "max-w-full truncate",
                          selected ? "font-medium text-foreground" : "text-muted-foreground"
                        )}
                      >
                        {t(APP_THEME_LABEL_KEYS[option])}
                      </span>
                    </Button>
                  )
                })}
              </div>
            </Field>

            {/* Local library directory (desktop only) */}
            {canPickDir && (
              <Field>
                <span className="text-sm font-medium">{t("local.settings.library_dir")}</span>
                <div className="rounded-lg bg-muted px-3 py-2 text-xs break-all text-muted-foreground">
                  {libraryRootDraft || bootstrap.defaultLibraryRoot}
                </div>
                <div className="flex flex-wrap gap-2">
                  <Button
                    type="button"
                    size="xs"
                    variant="secondary"
                    onClick={() => void handlePickDir()}
                    disabled={saving}
                  >
                    <FolderOpen />
                    {t("local.settings.pick_dir")}
                  </Button>
                  {libraryRootDraft !== bootstrap.defaultLibraryRoot && (
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost"
                      onClick={() => setLibraryRootDraft(bootstrap.defaultLibraryRoot)}
                      disabled={saving}
                    >
                      {t("local.settings.reset_dir")}
                    </Button>
                  )}
                </div>
              </Field>
            )}
          </>
        )}

        {activeSection === "sync" && <SyncSettingsSection />}

        {activeSection === "conflicts" && (
          <ConflictInboxSection
            items={visibleConflicts}
            onDismissed={(id) =>
              setConflictState((prev) => ({
                ...prev,
                dismissedIds: new Set(prev.dismissedIds).add(id),
              }))
            }
          />
        )}
      </div>

      {showFooter && (
        <DialogFooter>
          {showCloseButton && (
            <DialogClose
              render={<Button type="button" variant="soft" onClick={onClose} disabled={saving} />}
            >
              {t("local.common.close")}
            </DialogClose>
          )}
          {activeSection === "general" && canPickDir && (
            <Button type="button" onClick={() => void handleSave()} disabled={saving || !isDirty}>
              {saving && <LoaderCircle className="animate-spin" />}
              {saving ? t("local.settings.saving") : t("local.settings.save")}
            </Button>
          )}
        </DialogFooter>
      )}
    </>
  )
}

function SyncSettingsSection() {
  const { t } = useTranslation()
  const {
    workspaceBinding,
    syncStatus,
    discoverServer,
    loginAndBind,
    logoutToLocal,
    switchWorkspace,
    triggerSync,
  } = useAppRuntime()
  const [serverUrlId, usernameId, passwordId, upgradeId] = [useId(), useId(), useId(), useId()]

  const [serverUrl, setServerUrl] = useState("")
  const [username, setUsername] = useState("")
  const [password, setPassword] = useState("")
  const [upgradeLocalWorkspace, setUpgradeLocalWorkspace] = useState(false)
  const [discoveredServer, setDiscoveredServer] = useState<ServerDiscoveryInfo | null>(null)
  const [discoveryError, setDiscoveryError] = useState(false)
  const [busyAction, setBusyAction] = useState<SyncBusyAction>(null)
  const [pendingConfirm, setPendingConfirm] = useState<SyncConfirmAction | null>(null)
  const [syncNotice, setSyncNotice] = useState<SyncNoticeKey | null>(null)

  const conn = syncStatus.connection
  const isClockDrift = conn.state === "online_full_duplex" && conn.clock_drift_paused
  const isRebasing = conn.state === "local_rebasing"
  const seqSuffix =
    isRebasing || (conn.state === "catching_up" && conn.target_seq !== null)
      ? ` (#${conn.target_seq})`
      : ""
  const isBusy = busyAction !== null
  const workspaceLabel =
    workspaceBinding.mode === "bound_remote"
      ? workspaceBinding.server_url
      : t("local.sync.workspace.local_only")

  const runAction = async (action: Exclude<SyncBusyAction, null>, work: () => Promise<void>) => {
    if (isBusy) return
    setBusyAction(action)
    setSyncNotice(null)
    try {
      await work()
    } catch {
      // Host emits localized error event.
    } finally {
      setBusyAction(null)
    }
  }

  const handleDiscover = () =>
    runAction("discover", async () => {
      const trimmed = serverUrl.trim()
      if (!trimmed) return
      setDiscoveryError(false)
      try {
        setDiscoveredServer(await discoverServer(trimmed))
      } catch {
        setDiscoveredServer(null)
        setDiscoveryError(true)
      }
    })

  const handleLoginAndBind = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    const trimmedUrl = (discoveredServer?.serverUrl ?? serverUrl).trim()
    const trimmedUser = username.trim()
    if (!trimmedUrl || !trimmedUser || password.length === 0) return
    void runAction("bind", async () => {
      await loginAndBind({
        serverUrl: trimmedUrl,
        username: trimmedUser,
        password,
        upgradeLocalWorkspace,
      })
      setPassword("")
      setDiscoveredServer(null)
      setDiscoveryError(false)
    })
  }

  const handleConfirmAction = () => {
    if (pendingConfirm === "switch_local") {
      return runAction("switch", async () => {
        await switchWorkspace({ mode: "unbound_local" })
        setPendingConfirm(null)
        setSyncNotice("local.sync.workspace.switched")
      })
    }
    return runAction("logout", async () => {
      await logoutToLocal()
      setPendingConfirm(null)
      setSyncNotice("local.sync.server.switched_local")
    })
  }

  return (
    <div role="tabpanel" className="flex flex-col gap-4">
      <div className="flex flex-col gap-2 rounded-lg bg-muted/60 px-3 py-2.5 text-xs">
        <div className="font-medium text-foreground break-all">
          {interpolate(t("local.sync.workspace.current"), { workspace: workspaceLabel })}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2 text-muted-foreground">
          <span>{t("local.sync.status.label")}</span>
          <span
            data-sync-state={conn.state}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 font-medium",
              isClockDrift ? "bg-destructive/15 text-destructive" : "bg-background text-foreground"
            )}
          >
            {isRebasing && <LoaderCircle className="size-3 animate-spin" />}
            {isClockDrift && <AlertTriangle className="size-3" />}
            <span>
              {t(getSyncStatusLabelKey(conn))}
              {seqSuffix}
            </span>
          </span>
        </div>
      </div>

      {syncNotice && (
        <Alert>
          <Check />
          <AlertDescription>
            {syncNotice === "local.sync.workspace.switched"
              ? interpolate(t("local.sync.workspace.switched"), {
                  workspace: t("local.sync.workspace.local_only"),
                })
              : t(syncNotice)}
          </AlertDescription>
        </Alert>
      )}

      {workspaceBinding.mode === "unbound_local" ? (
        <form onSubmit={handleLoginAndBind} className="flex flex-col gap-3">
          <div className="flex items-center gap-1.5 text-sm font-medium">
            <Cloud className="size-4" />
            <span>{t("local.sync.server.title")}</span>
          </div>
          <Field>
            <Label htmlFor={serverUrlId} className="text-xs font-medium text-muted-foreground">
              {t("local.sync.server.url_label")}
            </Label>
            <div className="flex gap-2">
              <input
                id={serverUrlId}
                type="text"
                inputMode="url"
                autoComplete="url"
                value={serverUrl}
                onChange={(e) => {
                  setServerUrl(e.target.value)
                  setDiscoveryError(false)
                  setDiscoveredServer(null)
                }}
                placeholder={t("local.sync.server.url_placeholder")}
                disabled={isBusy}
                className={cn("min-w-0 flex-1", INPUT_CLASS)}
              />
              <Button
                type="button"
                size="xs"
                variant="secondary"
                disabled={isBusy || serverUrl.trim().length === 0}
                onClick={() => void handleDiscover()}
              >
                {busyAction === "discover" && <LoaderCircle className="animate-spin" />}
                {busyAction === "discover"
                  ? t("local.sync.server.discovering")
                  : t("local.sync.server.discover")}
              </Button>
            </div>
          </Field>

          {discoveredServer && (
            <div className="rounded-lg bg-muted px-3 py-2 text-xs text-muted-foreground">
              <div className="font-medium text-foreground break-all">
                {interpolate(t("local.sync.server.discovered"), {
                  server: discoveredServer.serverUrl,
                })}
              </div>
              <div className="mt-0.5 font-mono text-2xs break-all">
                {discoveredServer.systemInfo.server_id} · v
                {discoveredServer.systemInfo.protocol_version}
              </div>
            </div>
          )}

          {discoveryError && (
            <Alert>
              <AlertCircle />
              <AlertDescription>{t("local.sync.server.discover_failed")}</AlertDescription>
            </Alert>
          )}

          <Field>
            <Label htmlFor={usernameId} className="text-xs font-medium text-muted-foreground">
              {t("local.sync.server.username_label")}
            </Label>
            <input
              id={usernameId}
              type="text"
              autoComplete="username"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              disabled={isBusy}
              className={INPUT_CLASS}
            />
          </Field>

          <Field>
            <Label htmlFor={passwordId} className="text-xs font-medium text-muted-foreground">
              {t("local.sync.server.password_label")}
            </Label>
            <input
              id={passwordId}
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              disabled={isBusy}
              className={INPUT_CLASS}
            />
          </Field>

          <Label
            htmlFor={upgradeId}
            className="flex cursor-pointer items-center gap-2 text-xs font-normal text-foreground"
          >
            <input
              id={upgradeId}
              type="checkbox"
              checked={upgradeLocalWorkspace}
              onChange={(e) => setUpgradeLocalWorkspace(e.target.checked)}
              disabled={isBusy}
              className="size-4 rounded border-input accent-primary"
            />
            <span>
              {t("local.sync.workspace.local_only")} ({t("local.sync.server.login_bind")})
            </span>
          </Label>

          <div className="flex justify-end">
            <Button
              type="submit"
              disabled={
                isBusy ||
                serverUrl.trim().length === 0 ||
                username.trim().length === 0 ||
                password.length === 0
              }
            >
              {busyAction === "bind" && <LoaderCircle className="animate-spin" />}
              {busyAction === "bind"
                ? t("local.sync.server.binding")
                : t("local.sync.server.login_bind")}
            </Button>
          </div>
        </form>
      ) : (
        <div className="flex flex-col gap-3">
          <div className="rounded-lg border border-border px-3 py-2 text-xs font-medium text-foreground break-all">
            {interpolate(t("local.sync.server.bound"), { server: workspaceBinding.server_url })}
          </div>

          {isClockDrift && (
            <Alert>
              <AlertTriangle />
              <AlertDescription className="flex flex-col gap-2">
                <span className="font-medium">{t("local.sync.clock_drift_paused")}</span>
                <span>{t("local.sync.clock_drift_hint")}</span>
                <div>
                  <Button
                    type="button"
                    size="xs"
                    variant="secondary"
                    disabled={isBusy}
                    onClick={() => void runAction("sync", triggerSync)}
                  >
                    <RefreshCw className={cn(busyAction === "sync" && "animate-spin")} />
                    {t("local.sync.clock_drift_retry")}
                  </Button>
                </div>
              </AlertDescription>
            </Alert>
          )}

          {isRebasing && (
            <Alert>
              <LoaderCircle className="animate-spin" />
              <AlertDescription>
                {t("local.sync.status.local_rebasing")} (#{conn.target_seq})
              </AlertDescription>
            </Alert>
          )}

          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              size="xs"
              variant="secondary"
              disabled={isBusy}
              onClick={() => void runAction("sync", triggerSync)}
            >
              <RefreshCw className={cn(busyAction === "sync" && "animate-spin")} />
              {busyAction === "sync"
                ? t("local.sync.status.catching_up")
                : t("local.common.reload")}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="secondary"
              disabled={isBusy}
              onClick={() => setPendingConfirm("switch_local")}
            >
              <ArrowLeftRight />
              {t("local.sync.workspace.switch")}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="ghost"
              disabled={isBusy}
              onClick={() => setPendingConfirm("logout")}
            >
              <LogOut />
              {t("local.sync.server.logout")}
            </Button>
          </div>

          {pendingConfirm && (
            <Alert>
              <AlertCircle />
              <AlertDescription className="flex flex-col gap-2">
                <span className="font-medium">
                  {pendingConfirm === "switch_local"
                    ? interpolate(t("local.sync.workspace.switch_confirm_title"), {
                        workspace: t("local.sync.workspace.local_only"),
                      })
                    : t("local.sync.server.logout_confirm_title")}
                </span>
                <span>
                  {pendingConfirm === "switch_local"
                    ? t("local.sync.workspace.switch_confirm_desc")
                    : t("local.sync.server.logout_confirm_desc")}
                </span>
                <div className="flex flex-wrap gap-2">
                  <Button
                    type="button"
                    size="xs"
                    variant="ghost"
                    disabled={isBusy}
                    onClick={() => setPendingConfirm(null)}
                  >
                    {t("local.common.cancel")}
                  </Button>
                  <Button
                    type="button"
                    size="xs"
                    variant="secondary"
                    disabled={isBusy}
                    onClick={() => void handleConfirmAction()}
                  >
                    {(busyAction === "switch" || busyAction === "logout") && (
                      <LoaderCircle className="animate-spin" />
                    )}
                    {pendingConfirm === "switch_local"
                      ? busyAction === "switch"
                        ? t("local.sync.workspace.switching")
                        : t("local.sync.workspace.switch_confirm_action")
                      : busyAction === "logout"
                        ? t("local.common.loading")
                        : t("local.sync.server.logout_confirm_action")}
                  </Button>
                </div>
              </AlertDescription>
            </Alert>
          )}
        </div>
      )}
    </div>
  )
}

function ConflictInboxSection({
  items,
  onDismissed,
}: {
  items: readonly ConflictInboxItem[]
  onDismissed: (commandId: UUID) => void
}) {
  const { t, locale } = useTranslation()
  const [dismissingIds, setDismissingIds] = useState<ReadonlySet<UUID>>(() => new Set())
  const [dismissingAll, setDismissingAll] = useState(false)

  const handleDismiss = async (targetCommandId: UUID) => {
    if (dismissingAll || dismissingIds.has(targetCommandId)) return
    setDismissingIds((prev) => new Set(prev).add(targetCommandId))
    try {
      await library.conflictInbox.dismiss(targetCommandId, createCommandId())
      onDismissed(targetCommandId)
    } catch {
      // Host emits localized error event.
    } finally {
      setDismissingIds((prev) => {
        const next = new Set(prev)
        next.delete(targetCommandId)
        return next
      })
    }
  }

  const handleDismissAll = async () => {
    if (dismissingAll || items.length === 0) return
    setDismissingAll(true)
    try {
      for (const item of items) {
        await library.conflictInbox.dismiss(item.commandId, createCommandId())
        onDismissed(item.commandId)
      }
    } catch {
      // Host emits localized error event.
    } finally {
      setDismissingAll(false)
    }
  }

  return (
    <div role="tabpanel" className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("local.conflict_inbox.description")}</p>
      {items.length === 0 ? (
        <div className="rounded-lg bg-muted/60 px-3 py-6 text-center text-xs text-muted-foreground">
          {t("local.conflict_inbox.empty")}
        </div>
      ) : (
        <>
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>{interpolate(t("local.conflict_inbox.count"), { count: items.length })}</span>
            {items.length > 1 && (
              <Button
                type="button"
                size="xs"
                variant="ghost"
                disabled={dismissingAll}
                onClick={() => void handleDismissAll()}
              >
                {dismissingAll && <LoaderCircle className="animate-spin" />}
                {t("local.conflict_inbox.dismiss_all")}
              </Button>
            )}
          </div>
          <ul className="flex flex-col gap-2">
            {items.map((item) => {
              const busy = dismissingAll || dismissingIds.has(item.commandId)
              return (
                <li
                  key={item.commandId}
                  className="flex items-start justify-between gap-3 rounded-lg border border-border px-3 py-2.5 text-xs"
                >
                  <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <span className="font-medium text-foreground break-all">{item.errorKey}</span>
                    <span className="font-mono text-2xs break-all text-muted-foreground">
                      {item.commandId}
                    </span>
                    <span className="text-2xs text-muted-foreground">
                      {formatConflictTime(item.detectedAt, locale)}
                    </span>
                  </div>
                  <Button
                    type="button"
                    size="xs"
                    variant="secondary"
                    disabled={busy}
                    onClick={() => void handleDismiss(item.commandId)}
                  >
                    {busy && <LoaderCircle className="animate-spin" />}
                    {t("local.conflict_inbox.dismiss")}
                  </Button>
                </li>
              )
            })}
          </ul>
        </>
      )}
    </div>
  )
}
