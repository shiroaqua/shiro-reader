import { Upload } from "lucide-react"
import { Badge } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { cn } from "cn"

export function ImportPanelMinimizedButton({
  remaining,
  failed,
  label,
  onExpand,
}: {
  remaining: number
  failed: number
  label: string
  onExpand: () => void
}) {
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-lg"
      aria-label={label}
      title={label}
      onClick={onExpand}
      className="relative size-12 rounded-full bg-popover text-popover-foreground shadow-raised hover:bg-accent hover:text-accent-foreground pointer-coarse:size-12"
    >
      <Upload
        aria-hidden="true"
        className={cn("size-5", remaining > 0 && "animate-pulse")}
      />
      {remaining > 0 && (
        <Badge
          data-import-badge-remaining=""
          variant="solid"
          size="sm"
          className="absolute -top-1 -left-1 ring-2 ring-background"
        >
          {remaining}
        </Badge>
      )}
      {failed > 0 && (
        <Badge
          data-import-badge-failed=""
          variant="destructive"
          size="sm"
          className="absolute -top-1 -right-1 ring-2 ring-background"
        >
          {failed}
        </Badge>
      )}
    </Button>
  )
}
