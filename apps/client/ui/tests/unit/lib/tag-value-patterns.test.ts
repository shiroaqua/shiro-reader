import { describe, expect, it } from "vitest"
import { enLocal } from "@shiro/ui-shared/lib/locales/en/local"
import {
  LANGUAGE_OPTIONS,
  VALUE_TYPES,
  isValidTagName,
  isValueValid,
  valueTypeLabelKey,
  type ValueType,
} from "@shiro/ui-shared/lib/tag-value-patterns"
import { PRESET_TAG_VALUE_REGEXES } from "../../support/builders"
import { FakeLibrary } from "../../support/fake-library"

describe("tag-value-patterns", () => {
  it("populates backend preset regexes via tagDefine and ships all 185 unique ISO language options", async () => {
    expect(LANGUAGE_OPTIONS).toHaveLength(185)
    const codes = LANGUAGE_OPTIONS.map(({ code }) => code)
    expect(new Set(codes).size).toBe(185)
    expect(codes.slice(0, 4)).toEqual(["zh-Hans", "zh-Hant", "en", "ja"])

    const library = new FakeLibrary()
    for (const type of VALUE_TYPES) {
      expect(enLocal[valueTypeLabelKey(type)].trim().length).toBeGreaterThan(0)
      const created = await library.tagDefine({
        name: `preset.${type.replace("_", ".")}`,
        parent_id: null,
        color: "#75a9cc",
        value_type: type,
      })
      expect(created.value_regex).toBe(PRESET_TAG_VALUE_REGEXES[type])
    }
  })

  describe("isValidTagName", () => {
    it.each<[string, boolean]>([
      ["Author", true],
      ["tag.custom", true],
      ["科幻2026", true],
      ["with space", false],
      ["with-dash", false],
      ["tag_underscore", false],
      ["#hash", false],
      ["", false],
    ])("validates tag name %j -> %s", (name, expected) => {
      expect(isValidTagName(name)).toBe(expected)
    })
  })

  describe("isValueValid with backend preset rules", () => {
    it("validates preset patterns across all TagValueTypes", async () => {
      const library = new FakeLibrary()
      const rules = new Map<
        ValueType,
        Awaited<ReturnType<typeof library.tagDefine>>
      >()
      for (const type of VALUE_TYPES) {
        rules.set(
          type,
          await library.tagDefine({
            name: `rule.${type.replace("_", ".")}`,
            parent_id: null,
            color: "#75a9cc",
            value_type: type,
          })
        )
      }

      const cases: [ValueType, string, boolean][] = [
        ["none", "", true],
        ["none", "anything", false],
        ["number", "42", true],
        ["number", "-3.14", true],
        ["number", "0", true],
        ["number", "12.", false],
        ["number", ".5", false],
        ["number", "abc", false],
        ["text", "Any non-empty string", true],
        ["text", "", false],
        ["language", "zh-Hans", true],
        ["language", "zh-Hant", true],
        ["language", "en", true],
        ["language", "zu", true],
        ["language", "EN", false],
        ["language", "xx-invalid", false],
        ["clc", "TP312.8", true],
        ["clc", "I247.5", true],
        ["clc", "tp312", false],
        ["clc", "TP312.", false],
        ["ddc", "005.133", true],
        ["ddc", "800", true],
        ["ddc", "05.1", false],
        ["ddc", "005.", false],
        ["lcc", "QA76.73.R8", true],
        ["lcc", "PS3566", true],
        ["lcc", "1234", false],
        ["lcc", "ABCD12", false],
      ]

      for (const [type, value, expected] of cases) {
        expect(isValueValid(rules.get(type)!, value), `${type}:${value}`).toBe(
          expected
        )
      }
    })

    it("enforces proleptic Gregorian calendar dates including leap-year rules", async () => {
      const library = new FakeLibrary()
      const dateRule = await library.tagDefine({
        name: "PublishedDate",
        parent_id: null,
        color: "#75a9cc",
        value_type: "date",
      })

      const cases: [string, boolean][] = [
        ["2024-02-29", true],
        ["2000-02-29", true],
        ["2026-12-31", true],
        ["2025-02-29", false],
        ["1900-02-29", false],
        ["2026-02-31", false],
        ["2026-04-31", false],
        ["2026-00-15", false],
        ["2026-13-01", false],
        ["2026-01-00", false],
        ["2026/01/01", false],
        ["", false],
      ]

      for (const [value, expected] of cases) {
        expect(isValueValid(dateRule, value), `date:${value}`).toBe(expected)
      }
    })

    it("enforces ISBN-13, ISBN-10, and ISSN check-digit rules", async () => {
      const library = new FakeLibrary()
      const codeRule = await library.tagDefine({
        name: "Code",
        parent_id: null,
        color: "#75a9cc",
        value_type: "issn_isbn",
      })

      const cases: [string, boolean][] = [
        ["978-0-306-40615-7", true],
        ["9780306406157", true],
        ["978-0-13-110362-7", true],
        ["978-1-86197-876-9", true],
        ["978-0-470-05902-9", true],
        ["979-10-90636-07-1", true],
        ["978-0-596-52068-7", true],
        ["978-0-306-40615-8", false],
        ["977-0-306-40615-7", false],
        ["0-306-40615-2", true],
        ["0306406152", true],
        ["0-8044-2957-X", true],
        ["0-8044-2957-x", true],
        ["0-8044-2957-1", false],
        ["0-306-40615-X", false],
        ["0378-5955", true],
        ["03785955", true],
        ["2434-561X", true],
        ["2434-561x", true],
        ["0028-0836", true],
        ["0317-8471", true],
        ["0378-5950", false],
        ["2434-5610", false],
        ["", false],
      ]

      for (const [value, expected] of cases) {
        expect(isValueValid(codeRule, value), `issn_isbn:${value}`).toBe(
          expected
        )
      }
    })

    it("falls back gracefully when server supplies JS-unsupported regex syntax", () => {
      const unsupportedSyntaxRule = {
        value_type: "text" as const,
        value_regex: "(?invalid",
      }
      expect(isValueValid(unsupportedSyntaxRule, "non-empty")).toBe(true)
      expect(isValueValid(unsupportedSyntaxRule, "")).toBe(false)
    })
  })
})
