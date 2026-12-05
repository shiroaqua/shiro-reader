import { describe, expect, it, vi } from "vitest"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"

const UUID_V7_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

describe("command-id (UUIDv7)", () => {
  it("generates lowercase RFC 9562 UUIDv7 strings with accurate 48-bit timestamp prefix", () => {
    vi.useFakeTimers()
    // RFC 9562 Appendix A.6 reference timestamp: 2022-02-22T19:22:22.000Z (0x017f22e279b0)
    vi.setSystemTime(1645557742000)

    const id = createCommandId()
    expect(id).toMatch(UUID_V7_REGEX)
    expect(id.startsWith("017f22e2-79b0-7")).toBe(true)
  })

  it("maintains strict lexicographical monotonicity within the same millisecond and across clock regression", () => {
    vi.useFakeTimers()
    vi.setSystemTime(1700000000000)

    let prev = createCommandId()
    expect(prev).toMatch(UUID_V7_REGEX)

    // 5,000 calls at the exact same millisecond forces 12-bit counter rollover past 0x0fff
    for (let i = 0; i < 5_000; i += 1) {
      const next = createCommandId()
      expect(next).toMatch(UUID_V7_REGEX)
      expect(prev < next).toBe(true)
      prev = next
    }

    // Clock steps backwards by 10 seconds -> still strictly monotonic
    vi.setSystemTime(1699999990000)
    const afterRegression = createCommandId()
    expect(afterRegression).toMatch(UUID_V7_REGEX)
    expect(prev < afterRegression).toBe(true)
  })
})
