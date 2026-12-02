export function isElementNode(node: Node | null): node is Element {
  return node !== null && node.nodeType === 1
}

export function isElementDisplayNone(doc: Document, element: Element): boolean {
  const inlineStyle = (element as { readonly style?: CSSStyleDeclaration }).style
  if (inlineStyle && inlineStyle.display === "none") {
    return true
  }

  const rawStyleAttr = element.getAttribute("style")
  if (
    rawStyleAttr &&
    /(?:^|;)\s*display\s*:\s*none\s*(?:;|$)/i.test(rawStyleAttr)
  ) {
    return true
  }

  const computed = doc.defaultView?.getComputedStyle?.(element)
  return computed?.display === "none"
}

export function normalizeBlockText(raw: string): string {
  return raw.replace(/\s+/g, " ").trim()
}
