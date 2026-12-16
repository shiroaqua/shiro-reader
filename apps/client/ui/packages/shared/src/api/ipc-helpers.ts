import {
  commands,
  type PersistedWorkspaceSelection,
} from "@shiro/ui-shared/api/bindings"
import type { WorkspaceSwitchTarget } from "@shiro/ui-shared/lib/types"

let activeCoverUrlBase = "shiro-cover://localhost/book/"

export function setCoverUrlBase(urlBase: string): void {
  if (urlBase.trim().length > 0) {
    activeCoverUrlBase = urlBase.endsWith("/") ? urlBase : `${urlBase}/`
  }
}

export function getBookCoverProtocolUrl(bookId: string): string {
  return `${activeCoverUrlBase}${encodeURIComponent(bookId)}`
}

export function getCustomFontProtocolUrl(
  fontUrlBase: string,
  fontId: string
): string {
  const normalizedBase = fontUrlBase.endsWith("/")
    ? fontUrlBase
    : `${fontUrlBase}/`
  return `${normalizedBase}${encodeURIComponent(fontId)}`
}

function isArrayBufferLike(value: unknown): value is ArrayBuffer {
  return (
    value instanceof ArrayBuffer ||
    Object.prototype.toString.call(value) === "[object ArrayBuffer]"
  )
}

export function toArrayBuffer(raw: unknown): ArrayBuffer {
  if (isArrayBufferLike(raw)) {
    return raw
  }
  if (raw instanceof Uint8Array || ArrayBuffer.isView(raw)) {
    const view =
      raw instanceof Uint8Array
        ? raw
        : new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength)
    if (
      isArrayBufferLike(view.buffer) &&
      view.byteOffset === 0 &&
      view.byteLength === view.buffer.byteLength
    ) {
      return view.buffer
    }
    const copy = new Uint8Array(view.byteLength)
    copy.set(view)
    return copy.buffer
  }
  if (Array.isArray(raw)) {
    const bytes = new Uint8Array(raw.length)
    for (let i = 0; i < raw.length; i += 1) {
      const value = raw[i]
      if (typeof value !== "number") {
        throw new Error("Expected numeric byte array from binary IPC response")
      }
      bytes[i] = value
    }
    return bytes.buffer
  }
  throw new Error("Unexpected binary IPC response payload")
}

export function normalizeWorkspaceSwitchTarget(
  target: WorkspaceSwitchTarget
): PersistedWorkspaceSelection {
  if (target.mode === "unbound_local") {
    return { mode: "unbound_local" }
  }
  return {
    mode: "bound_remote",
    server_id: target.server_id,
    user_id: target.user_id,
  }
}

export async function openReaderExternalUrl(url: string): Promise<void> {
  const androidBridge =
    typeof window !== "undefined" ? window.__SHIRO_ANDROID_READER__ : undefined
  if (androidBridge?.openExternalUrl) {
    const accepted = androidBridge.openExternalUrl(url)
    if (!accepted) {
      throw new Error("Unsupported or invalid external URL")
    }
    return
  }
  await commands.readerOpenExternalUrl(url)
}
