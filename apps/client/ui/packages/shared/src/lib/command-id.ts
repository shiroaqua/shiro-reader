import { v7 as uuidv7 } from "uuid"
import type { UUID } from "./types"

export function createCommandId(): UUID {
  return uuidv7()
}
