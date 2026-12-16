import js from "@eslint/js"
import globals from "globals"
import reactHooks from "eslint-plugin-react-hooks"
import reactRefresh from "eslint-plugin-react-refresh"
import tseslint from "typescript-eslint"
import { defineConfig, globalIgnores } from "eslint/config"

/**
 * Design-system guardrails (see the header of packages/shared/src/styles.css).
 * Class strings must stay on the token scales; feature code composes the
 * primitives in packages/shared/src/components/ui instead of re-styling raw
 * elements.
 */
const classStringRules = [
  {
    pattern: String.raw`/(^|[\s:])text-\[\d/`,
    message:
      "Use the type scale (text-2xs/xs/sm/base/lg/xl) instead of arbitrary text sizes.",
  },
  {
    pattern: String.raw`/(^|[\s:])rounded(-[trblse]{1,2})?-\[/`,
    message:
      "Use the radius scale (rounded-xs/rounded/sm/md/lg/xl/2xl/full) instead of arbitrary radii.",
  },
  {
    pattern: String.raw`/(^|[\s:])shadow-(xs|sm|md|lg|xl|2xl|black)(\s|$|\/)|(^|\s)shadow(\s|$)/`,
    message:
      "Flat UI: no decorative shadows. Floating layers use shadow-raised or shadow-overlay.",
  },
  {
    pattern: String.raw`/(^|[\s:])(bg|text|border|ring|fill|stroke|from|via|to|outline|divide|decoration|caret|accent|shadow|ring-offset)-(slate|gray|zinc|neutral|stone|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose|black|white)(-\d+)?(\/\d+)?(\s|$)/`,
    message:
      "Use semantic color tokens (foreground, muted, accent, primary, success, warning, info, destructive, ...) instead of Tailwind palette colors.",
  },
  {
    pattern: String.raw`/(^|[\s:])text-primary(\/\d+)?(\s|$)/`,
    message:
      "text-primary is unreadable on light themes (e.g. yellow); use text-accent-foreground.",
  },
]

const classStringSelectors = classStringRules.flatMap(({ pattern, message }) => [
  { selector: `Literal[value=${pattern}]`, message },
  { selector: `TemplateElement[value.raw=${pattern}]`, message },
])

const rawControlSelectors = [
  {
    selector: "JSXOpeningElement[name.name='button']",
    message:
      "Use Button, Toggle, ToggleGroup or TabsTrigger from components/ui instead of a raw <button>.",
  },
  {
    selector:
      "JSXOpeningElement[name.name='input']:has(JSXAttribute[name.name='type'][value.value='range'])",
    message: "Use Slider from components/ui instead of a raw range input.",
  },
  {
    selector: "JSXOpeningElement[name.name='label']",
    message: "Use Label from components/ui instead of a raw <label>.",
  },
]

export default defineConfig([
  globalIgnores(["**/dist", "**/node_modules", "packages/shared/src/api/bindings.ts"]),
  {
    files: ["**/*.{ts,tsx}"],
    extends: [
      js.configs.recommended,
      tseslint.configs.recommended,
      reactHooks.configs.flat.recommended,
      reactRefresh.configs.vite,
    ],
    languageOptions: {
      globals: globals.browser,
    },
    rules: {
      "react-refresh/only-export-components": "off",
    },
  },
  {
    files: ["packages/*/src/**/*.tsx"],
    ignores: ["packages/shared/src/components/ui/**"],
    rules: {
      "no-restricted-syntax": [
        "error",
        ...classStringSelectors,
        ...rawControlSelectors,
      ],
    },
  },
  {
    files: ["packages/shared/src/components/ui/**/*.tsx"],
    rules: {
      "no-restricted-syntax": ["error", ...classStringSelectors.slice(4)],
    },
  },
  {
    files: ["packages/shared/**/*.{ts,tsx}"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          patterns: [
            "@shiro/desktop-ui",
            "@shiro/desktop-ui/**",
            "@shiro/mobile-ui",
            "@shiro/mobile-ui/**",
            "**/desktop/**",
            "**/mobile/**",
          ],
        },
      ],
    },
  },
  {
    files: ["packages/desktop/**/*.{ts,tsx}"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          patterns: [
            "@shiro/mobile-ui",
            "@shiro/mobile-ui/**",
            "**/mobile/**",
          ],
        },
      ],
    },
  },
  {
    files: ["packages/mobile/**/*.{ts,tsx}"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          patterns: [
            "@shiro/desktop-ui",
            "@shiro/desktop-ui/**",
            "**/desktop/**",
          ],
        },
      ],
    },
  },
])
