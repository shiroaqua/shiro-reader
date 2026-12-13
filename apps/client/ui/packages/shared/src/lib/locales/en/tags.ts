import type { zhTagMessages } from "../zh/tags"

export const enTagMessages: Record<keyof typeof zhTagMessages, string> = {
  "tags.validation.reserved_prefix": "Tag name cannot start with reserved prefix “{prefix}”",
  "tags.rule.immutable_hint": "Tag value rules are locked after creation and cannot be changed later.",
  "tags.rule.none": "No value (boolean tag)",
  "tags.rule.single_enum": "Single choice",
  "tags.rule.multi_enum": "Multiple choice",
  "tags.rule.free_text": "Free text",
  "tags.rule.numeric": "Numeric value",
  "tags.split_suffix_hint": "A conflict suffix (“{suffix}”) was appended automatically due to concurrent tag edits. You can rename or merge it anytime.",
  "tags.delete.promote_children_hint": "Deleting this tag removes it from all books and promotes its direct child tags up one level.",
  "tags.merge.action": "Merge tags…",
  "tags.merge.title": "Merge tags",
  "tags.merge.description": "Transfer book assignments from “{source}” to the target tag and retire the source tag.",
  "tags.merge.select_target": "Select target tag",
  "tags.merge.incompatible_rule": "Only tags with compatible value rules can be merged.",
  "tags.merge.confirm": "Merge into “{target}”",
  "tags.merge.success": "Merged tag “{source}” into “{target}”",
}

// Exact dotted tag names map to user-facing translations in this isolated pool.
export const enTagNames: Record<string, string> = {
  ...enTagMessages,
}
