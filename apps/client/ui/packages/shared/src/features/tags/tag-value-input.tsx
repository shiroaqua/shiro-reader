import { Input } from "@shiro/ui-shared/components/ui/input"
import { NativeSelect } from "@shiro/ui-shared/components/ui/native-select"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import {
  inferTagValueType,
  isValueValid,
  LANGUAGE_OPTIONS,
  resolveTagValueRule,
} from "@shiro/ui-shared/lib/tag-value-patterns"
import type { Tag } from "@shiro/ui-shared/lib/types"
import { cn } from "cn"

/** Value field of a bound tag; its control follows the tag's value rule. */
export function TagValueInput({
  tag,
  value,
  disabled,
  onChange,
}: {
  readonly tag: Pick<Tag, "value_rule">
  readonly value: string
  readonly disabled: boolean
  readonly onChange: (value: string) => void
}) {
  const { t } = useTranslation()
  const rule = resolveTagValueRule(tag)
  const presetType = inferTagValueType(rule)
  const isDate = presetType === "date"
  const invalid = !isValueValid(rule, value)

  if (presetType === "language") {
    return (
      <NativeSelect
        value={value}
        disabled={disabled}
        required
        aria-label={t("local.tag.value")}
        aria-invalid={invalid}
        className="h-7 w-40 shrink-0"
        onChange={(event) => onChange(event.target.value)}
      >
        <option value="">{t("local.tag.language_placeholder")}</option>
        {LANGUAGE_OPTIONS.map(({ code, label }) => (
          <option key={code} value={code}>
            {label}
          </option>
        ))}
      </NativeSelect>
    )
  }

  return (
    <Input
      // The native date picker yields YYYY-MM-DD, which is what the date regex expects.
      type={isDate ? "date" : "text"}
      inputMode={presetType === "number" ? "decimal" : undefined}
      value={value}
      disabled={disabled}
      required
      aria-label={t("local.tag.value")}
      aria-invalid={invalid}
      placeholder={isDate ? undefined : t("local.tag.value_placeholder")}
      className={cn("h-7 shrink-0", isDate ? "w-40" : "w-32")}
      onChange={(event) => onChange(event.target.value)}
    />
  )
}
