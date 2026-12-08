import { describe, expect, it } from "vitest"
import {
  compositeRgbaOverRgb,
  getOrDetectDocumentSurface,
  isDarkRgb,
  parseCssColorToRgba,
  rgbToHex,
  sanitizeBackgroundImage,
  snapshotPublisherInlineBackgrounds,
  syncPublisherInlineBackgrounds,
} from "@shiro/ui-shared/features/reader/engine/epub/document-surface"
import { SHIRO_READER_STYLE_MARKER } from "@shiro/ui-shared/features/reader/settings/style-compiler"

describe("document-surface detection and color helpers", () => {
  it("parses CSS color formats, composites alpha over white, and computes WCAG dark threshold", () => {
    expect(parseCssColorToRgba("transparent")).toEqual({ r: 0, g: 0, b: 0, a: 0 })
    expect(parseCssColorToRgba("#abc")).toEqual({ r: 170, g: 187, b: 204, a: 1 })
    expect(parseCssColorToRgba("#1234")).toEqual({
      r: 17,
      g: 34,
      b: 51,
      a: 0x44 / 255,
    })
    expect(parseCssColorToRgba("#f6efe2")).toEqual({
      r: 246,
      g: 239,
      b: 226,
      a: 1,
    })
    expect(parseCssColorToRgba("#1c1d2180")).toEqual({
      r: 28,
      g: 29,
      b: 33,
      a: 0x80 / 255,
    })
    expect(parseCssColorToRgba("rgb(228, 222, 204)")).toEqual({
      r: 228,
      g: 222,
      b: 204,
      a: 1,
    })
    expect(parseCssColorToRgba("rgba(100%, 0%, 50%, 0.5)")).toEqual({
      r: 255,
      g: 0,
      b: 128,
      a: 0.5,
    })
    expect(parseCssColorToRgba("rgb(18 20 24 / 50%)")).toEqual({
      r: 18,
      g: 20,
      b: 24,
      a: 0.5,
    })
    expect(parseCssColorToRgba("color(srgb 0.2 0.4 0.6 / 0.8)")).toEqual({
      r: 51,
      g: 102,
      b: 153,
      a: 0.8,
    })
    expect(parseCssColorToRgba("ivory")).toEqual({
      r: 255,
      g: 255,
      b: 240,
      a: 1,
    })
    expect(parseCssColorToRgba("black")).toEqual({ r: 0, g: 0, b: 0, a: 1 })

    const overWhite = compositeRgbaOverRgb(
      { r: 0, g: 0, b: 0, a: 0.5 },
      { r: 255, g: 255, b: 255 }
    )
    expect(rgbToHex(overWhite.r, overWhite.g, overWhite.b)).toBe("#808080")
    expect(isDarkRgb(28, 29, 33)).toBe(true)
    expect(isDarkRgb(246, 239, 226)).toBe(false)
  })

  it("sanitizes background-image values to allow blob/data:image/gradients and reject remote/dangerous/relative URLs", () => {
    expect(sanitizeBackgroundImage(null)).toBeNull()
    expect(sanitizeBackgroundImage("none")).toBeNull()
    expect(sanitizeBackgroundImage('url("blob:http://localhost/paper-1")')).toBe(
      'url("blob:http://localhost/paper-1")'
    )
    expect(
      sanitizeBackgroundImage("url('data:image/png;base64,AAAA')")
    ).toBe("url('data:image/png;base64,AAAA')")
    expect(
      sanitizeBackgroundImage("linear-gradient(180deg, #fff, #eee)")
    ).toBe("linear-gradient(180deg, #fff, #eee)")
    expect(sanitizeBackgroundImage('url("https://evil.example/bg.png")')).toBeNull()
    expect(sanitizeBackgroundImage('url("http://evil.example/bg.png")')).toBeNull()
    expect(sanitizeBackgroundImage('url("javascript:alert(1)")')).toBeNull()
    expect(sanitizeBackgroundImage('url("images/paper.jpg")')).toBeNull()
    expect(
      sanitizeBackgroundImage(
        'url("https://evil.example/a.png"), linear-gradient(#111, #222)'
      )
    ).toBe("none, linear-gradient(#111, #222)")
  })

  it("detects plain, solid html/body, textured, dark, legacy bgcolor, SVG root, and FXL surfaces while ignoring ShiroReader styles", () => {
    // 1. Plain EPUB -> falls back to pure white #ffffff
    const plainDoc = document.implementation.createHTMLDocument("plain")
    document.body.appendChild(plainDoc.documentElement.cloneNode(true))
    expect(getOrDetectDocumentSurface(plainDoc)).toEqual({
      hasPublisherBackground: false,
      backgroundColorHex: "#ffffff",
      backgroundImage: null,
      backgroundRepeat: null,
      backgroundPosition: null,
      backgroundSize: null,
      isDark: false,
      foregroundColorHex: null,
    })

    // 2. Solid body color + Shiro style marker ignored during detection
    const bodyBgDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <head>
          <style>${SHIRO_READER_STYLE_MARKER}
          html, body { background-color: #1c1d21 !important; color: #d8dae0 !important; }</style>
        </head>
        <body style="background-color: #e4decc; color: #2b2620;">
          <p>Text</p>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    expect(getOrDetectDocumentSurface(bodyBgDoc)).toEqual({
      hasPublisherBackground: true,
      backgroundColorHex: "#e4decc",
      backgroundImage: null,
      backgroundRepeat: null,
      backgroundPosition: null,
      backgroundSize: null,
      isDark: false,
      foregroundColorHex: "#2b2620",
    })

    // 3. Solid html color with transparent body
    const htmlBgDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml" style="background-color: #dfeadf;">
        <body><p>Text</p></body>
      </html>`,
      "application/xhtml+xml"
    )
    expect(getOrDetectDocumentSurface(htmlBgDoc)).toMatchObject({
      hasPublisherBackground: true,
      backgroundColorHex: "#dfeadf",
      isDark: false,
    })

    // 4. html white reset + body beige -> body wins
    const bodyBeatsHtmlDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml" style="background-color: #ffffff;">
        <body style="background-color: #f6efe2;"><p>Text</p></body>
      </html>`,
      "application/xhtml+xml"
    )
    expect(getOrDetectDocumentSurface(bodyBeatsHtmlDoc)).toMatchObject({
      hasPublisherBackground: true,
      backgroundColorHex: "#f6efe2",
      isDark: false,
    })

    // 5. Textured body background-image (blob:) and FXL suppression
    const texturedDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <body style="background-color: #ede6d6; background-image: url('blob:http://localhost/paper'); background-repeat: repeat; background-position: center top; background-size: 100% auto;">
          <p>Text</p>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    expect(getOrDetectDocumentSurface(texturedDoc)).toEqual({
      hasPublisherBackground: true,
      backgroundColorHex: "#ede6d6",
      backgroundImage: 'url("blob:http://localhost/paper")',
      backgroundRepeat: "repeat",
      backgroundPosition: "center top",
      backgroundSize: "100% auto",
      isDark: false,
      foregroundColorHex: null,
    })
    expect(
      getOrDetectDocumentSurface(texturedDoc, { isFixedLayout: true })
    ).toMatchObject({
      hasPublisherBackground: true,
      backgroundColorHex: "#ede6d6",
      backgroundImage: null,
      backgroundRepeat: null,
      backgroundPosition: null,
      backgroundSize: null,
      isDark: false,
    })

    // 6. Dark EPUB
    const darkDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <body style="background-color: #16181d; color: #e2e8f0;"><p>Night</p></body>
      </html>`,
      "application/xhtml+xml"
    )
    expect(getOrDetectDocumentSurface(darkDoc)).toMatchObject({
      hasPublisherBackground: true,
      backgroundColorHex: "#16181d",
      isDark: true,
      foregroundColorHex: "#e2e8f0",
    })

    // 7. Legacy bgcolor attribute
    const legacyDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <body bgcolor="#faf0e6"><p>Legacy</p></body>
      </html>`,
      "application/xhtml+xml"
    )
    expect(getOrDetectDocumentSurface(legacyDoc)).toMatchObject({
      hasPublisherBackground: true,
      backgroundColorHex: "#faf0e6",
      isDark: false,
    })

    // 8. SVG root document (doc.body === null)
    const svgDoc = new DOMParser().parseFromString(
      `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 1200"><rect width="800" height="1200"/></svg>`,
      "image/svg+xml"
    )
    expect(svgDoc.body).toBeNull()
    expect(getOrDetectDocumentSurface(svgDoc)).toEqual({
      hasPublisherBackground: false,
      backgroundColorHex: "#ffffff",
      backgroundImage: null,
      backgroundRepeat: null,
      backgroundPosition: null,
      backgroundSize: null,
      isDark: false,
      foregroundColorHex: null,
    })
  })

  it("snapshots and losslessly restores descendant inline backgrounds across override <-> default transitions", () => {
    const doc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml" style="background: #e4decc !important;">
        <body bgcolor="#f9f9f9" style="background: #e4decc !important; color: #222;">
          <p id="highlight-box" style="background-color: rgb(123, 190, 238) !important; margin-top: 8px;">Box</p>
          <p id="legacy-box" bgcolor="#fff8dc" background="bg.png">Legacy</p>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    snapshotPublisherInlineBackgrounds(doc)

    // In default mode: html/body inline backgrounds are cleared (hoisted), descendants preserved
    syncPublisherInlineBackgrounds(doc, "default")
    expect(doc.documentElement.style.getPropertyValue("background")).toBe("")
    expect(doc.body.style.getPropertyValue("background")).toBe("")
    expect(doc.body.getAttribute("bgcolor")).toBeNull()
    const box = doc.getElementById("highlight-box") as HTMLElement
    expect(box.style.backgroundColor).toBe("rgb(123, 190, 238)")
    expect(box.style.marginTop).toBe("8px")
    expect(doc.getElementById("legacy-box")?.getAttribute("bgcolor")).toBe("#fff8dc")

    // Switch to override preset: descendants cleared
    syncPublisherInlineBackgrounds(doc, "override")
    expect(box.style.backgroundColor).toBe("")
    expect(box.style.marginTop).toBe("8px")
    expect(doc.getElementById("legacy-box")?.getAttribute("bgcolor")).toBeNull()

    // Switch back to default: descendants losslessly restored
    syncPublisherInlineBackgrounds(doc, "default")
    expect(box.style.backgroundColor).toBe("rgb(123, 190, 238)")
    expect(box.style.getPropertyPriority("background-color")).toBe("important")
    expect(doc.getElementById("legacy-box")?.getAttribute("bgcolor")).toBe("#fff8dc")
    expect(doc.getElementById("legacy-box")?.getAttribute("background")).toBe("bg.png")
  })
})
