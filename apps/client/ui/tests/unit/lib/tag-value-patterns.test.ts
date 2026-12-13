import { waitFor } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { enLocal } from "@shiro/ui-shared/lib/locales/en/local"
import {
  LANGUAGE_OPTIONS,
  PRESET_TAG_VALUE_REGEXES,
  VALUE_TYPES,
  inferTagValueType,
  isValidTagName,
  isValueValid,
  presetTagValueRule,
  tagHasValue,
  valueTypeLabelKey,
  type ValueType,
} from "@shiro/ui-shared/lib/tag-value-patterns"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type TagTreeNode,
  type TagValueRule,
} from "@shiro/ui-shared/lib/types"
import { getRegionSnapshot, subscribeRegion } from "@shiro/ui-shared/region"
import { FakeLibrary } from "../../support/fake-library"
import { tauriTestHost } from "../../support/mock-tauri"

async function subscribeTagTree(library: FakeLibrary): Promise<() => void> {
  tauriTestHost.attachLibrary(library)
  const unsubscribe = subscribeRegion({ kind: "tag_tree" }, () => {})
  await waitFor(() => {
    expect(getRegionSnapshot({ kind: "tag_tree" })).toBeDefined()
  })
  return unsubscribe
}

function findTagInSnapshot(id: string): TagTreeNode {
  const tree = getRegionSnapshot({ kind: "tag_tree" }) ?? []
  const found = tree.find((node) => node.id === id)
  if (!found) {
    throw new Error(`Expected tag ${id} in tag_tree snapshot`)
  }
  return found
}

function requireTagValueRule(tag: TagTreeNode): TagValueRule {
  if (!tag.value_rule) {
    throw new Error(`Expected tag ${tag.id} to carry value_rule`)
  }
  return tag.value_rule
}

describe("tag-value-patterns", () => {
  it("persists preset TagValueRule via tagDefine, infers preset types, and ships all 185 unique ISO language options", async () => {
    expect(LANGUAGE_OPTIONS).toHaveLength(185)
    const codes = LANGUAGE_OPTIONS.map(({ code }) => code)
    expect(new Set(codes).size).toBe(185)
    expect(codes.slice(0, 4)).toEqual(["zh-Hans", "zh-Hant", "en", "ja"])

    expect(presetTagValueRule("none")).toEqual({ kind: "flag_only" })
    expect(presetTagValueRule("text")).toEqual({ kind: "free_text" })
    expect(
      inferTagValueType({ kind: "regex_constrained", pattern: "^[A-Z]{3}$" })
    ).toBe("text")
    expect(tagHasValue({ value_rule: { kind: "flag_only" } })).toBe(false)
    expect(tagHasValue({ value_rule: { kind: "free_text" } })).toBe(true)
    expect(
      tagHasValue({
        value_rule: { kind: "regex_constrained", pattern: "^[0-9]+$" },
      })
    ).toBe(true)

    const library = new FakeLibrary()
    const unsubscribe = await subscribeTagTree(library)
    try {
      for (const type of VALUE_TYPES) {
        expect(enLocal[valueTypeLabelKey(type)].trim().length).toBeGreaterThan(0)
        const expectedRule = presetTagValueRule(type)
        const id = crypto.randomUUID()
        const result = await library.tagDefine({
          id,
          name: `preset.${type.replace("_", ".")}`,
          parent_id: null,
          color: "#75a9cc",
          value_rule: expectedRule,
        })
        expect(result).toBeUndefined()
        const created = findTagInSnapshot(id)
        const storedRule = requireTagValueRule(created)
        expect(storedRule).toEqual(expectedRule)
        expect(inferTagValueType(storedRule)).toBe(type)
        expect(tagHasValue(created)).toBe(type !== "none")
        if (type === "none") {
          expect(storedRule).toEqual({ kind: "flag_only" })
        } else if (type === "text") {
          expect(storedRule).toEqual({ kind: "free_text" })
        } else {
          expect(storedRule).toEqual({
            kind: "regex_constrained",
            pattern: PRESET_TAG_VALUE_REGEXES[type],
          })
        }
      }
    } finally {
      unsubscribe()
    }
  })

  describe("isValidTagName", () => {
    it.each<[string, boolean]>([
      ["Author", true],
      ["tag.custom", true],
      ["科幻2026", true],
      ["Fiction (1)", true],
      ["Fiction (2)", true],
      ["科幻2026 (42)", true],
      ["tag.custom (18446744073709551615)", true],
      ["Fiction (0)", false],
      ["Fiction (01)", false],
      ["Fiction (18446744073709551616)", false],
      ["Fiction  (1)", false],
      ["Fiction(1)", false],
      ["Fiction (1) ", false],
      [`${RESERVED_TEMP_NAME_PREFIX}abc`, false],
      [RESERVED_TEMP_NAME_PREFIX, false],
      [`${RESERVED_TEMP_NAME_PREFIX}1 (1)`, false],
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
      const unsubscribe = await subscribeTagTree(library)
      const rules = new Map<ValueType, TagValueRule>()
      try {
        for (const type of VALUE_TYPES) {
          const id = crypto.randomUUID()
          await library.tagDefine({
            id,
            name: `rule.${type.replace("_", ".")}`,
            parent_id: null,
            color: "#75a9cc",
            value_rule: presetTagValueRule(type),
          })
          rules.set(type, requireTagValueRule(findTagInSnapshot(id)))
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
      } finally {
        unsubscribe()
      }
    })

    it("enforces proleptic Gregorian calendar dates including leap-year rules", async () => {
      const library = new FakeLibrary()
      const unsubscribe = await subscribeTagTree(library)
      try {
        const id = crypto.randomUUID()
        await library.tagDefine({
          id,
          name: "PublishedDate",
          parent_id: null,
          color: "#75a9cc",
          value_rule: presetTagValueRule("date"),
        })
        const dateRule = requireTagValueRule(findTagInSnapshot(id))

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
      } finally {
        unsubscribe()
      }
    })

    it("enforces ISBN-13, ISBN-10, and ISSN check-digit rules", async () => {
      const library = new FakeLibrary()
      const unsubscribe = await subscribeTagTree(library)
      try {
        const id = crypto.randomUUID()
        await library.tagDefine({
          id,
          name: "Code",
          parent_id: null,
          color: "#75a9cc",
          value_rule: presetTagValueRule("issn_isbn"),
        })
        const codeRule = requireTagValueRule(findTagInSnapshot(id))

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
      } finally {
        unsubscribe()
      }
    })

    it("validates direct TagValueRule variants including custom regex and JS-unsupported regex fallback", () => {
      const flagOnlyRule: TagValueRule = { kind: "flag_only" }
      expect(isValueValid(flagOnlyRule, "")).toBe(true)
      expect(isValueValid(flagOnlyRule, "unexpected")).toBe(false)

      const freeTextRule: TagValueRule = { kind: "free_text" }
      expect(isValueValid(freeTextRule, "non-empty")).toBe(true)
      expect(isValueValid(freeTextRule, "")).toBe(false)

      const customRegexRule: TagValueRule = {
        kind: "regex_constrained",
        pattern: "^[A-Z]{2}-[0-9]{3}$",
      }
      expect(isValueValid(customRegexRule, "AB-123")).toBe(true)
      expect(isValueValid(customRegexRule, "ab-123")).toBe(false)
      expect(isValueValid(customRegexRule, "")).toBe(false)

      const unsupportedSyntaxRule: TagValueRule = {
        kind: "regex_constrained",
        pattern: "(?invalid",
      }
      expect(isValueValid(unsupportedSyntaxRule, "non-empty")).toBe(true)
      expect(isValueValid(unsupportedSyntaxRule, "")).toBe(false)
    })
  })
})
