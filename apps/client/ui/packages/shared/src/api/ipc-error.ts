import type { CommandErrorPayload_Serialize } from "@shiro/ui-shared/api/bindings"
import { notifyLocalError } from "@shiro/ui-shared/lib/error-notifications"

export type CommandErrorPayload = CommandErrorPayload_Serialize

export function isCommandErrorPayload(
  value: unknown
): value is CommandErrorPayload {
  if (typeof value !== "object" || value === null) return false
  const record = value as Record<string, unknown>
  return (
    typeof record["operationId"] === "string" &&
    typeof record["errorId"] === "string" &&
    typeof record["code"] === "number" &&
    typeof record["key"] === "string" &&
    (record["itemId"] === null || typeof record["itemId"] === "string")
  )
}

export class CommandError extends Error {
  readonly payload: CommandErrorPayload

  constructor(payload: CommandErrorPayload) {
    super(payload.key)
    this.name = "CommandError"
    this.payload = payload
  }
}

export function getCommandErrorPayload(
  error: unknown
): CommandErrorPayload | null {
  if (error instanceof CommandError) {
    return error.payload
  }
  return isCommandErrorPayload(error) ? error : null
}

export function getCommandErrorCode(error: unknown): number | null {
  return getCommandErrorPayload(error)?.code ?? null
}

export function getCommandErrorId(error: unknown): string | null {
  return getCommandErrorPayload(error)?.errorId ?? null
}

export function reportUnknownIpcError(error: unknown): void {
  if (getCommandErrorPayload(error) === null) {
    notifyLocalError("local.common.error.unknown")
  }
}
