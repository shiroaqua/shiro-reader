export const zhTagMessages = {
  "tags.validation.reserved_prefix": "标签名称不能以系统保留前缀“{prefix}”开头",
  "tags.rule.immutable_hint": "标签值规则在创建后终身只读，后续不可修改。",
  "tags.rule.none": "无附加值（纯标签）",
  "tags.rule.single_enum": "单选枚举",
  "tags.rule.multi_enum": "多选枚举",
  "tags.rule.free_text": "自由文本",
  "tags.rule.numeric": "数值",
  "tags.split_suffix_hint": "因并发编辑已自动附加冲突分裂尾缀（“{suffix}”），你可随时重命名或手动合并。",
  "tags.delete.promote_children_hint": "删除该标签会解除与书目的关联，并将其直接子标签自动上提一级。",
  "tags.merge.action": "合并标签…",
  "tags.merge.title": "合并标签",
  "tags.merge.description": "将“{source}”的书目标签关联迁移至目标标签，并移除来源标签。",
  "tags.merge.select_target": "选择目标标签",
  "tags.merge.incompatible_rule": "仅支持合并值规则兼容的标签。",
  "tags.merge.confirm": "合并至“{target}”",
  "tags.merge.success": "已将标签“{source}”合并至“{target}”",
}

// Exact dotted tag names map to user-facing translations in this isolated pool.
export const zhTagNames: Record<string, string> = {
  ...zhTagMessages,
}
