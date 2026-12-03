import { defineConfig, globalIgnores } from "eslint/config";
import nextVitals from "eslint-config-next/core-web-vitals";
import nextTs from "eslint-config-next/typescript";

export default defineConfig([
  ...nextVitals,
  ...nextTs,
  globalIgnores([".next/**", "out/**", "next-env.d.ts"]),
  // Words the pages show are in messages/, in every language (issue #423):
  // English written in a page is a lint error. Where a literal stays the
  // same in every language (a name, a config value, an example of what is
  // typed), the line says why it is let through.
  {
    files: ["app/**/*.tsx", "components/**/*.tsx"],
    rules: {
      "no-restricted-syntax": [
        "error",
        {
          selector: "JSXText[value=/[A-Za-z]{2,}/]",
          message: "Words the dashboard shows go in messages/ (apps/dashboard/README.md, Words).",
        },
        {
          selector:
            "JSXAttribute[name.name=/^(aria-label|title|placeholder|alt)$/] > Literal[value=/[A-Za-z]{2,}/]",
          message: "Words the dashboard shows go in messages/ (apps/dashboard/README.md, Words).",
        },
        {
          selector:
            "JSXAttribute[name.name=/^(aria-label|title|placeholder|alt)$/] > JSXExpressionContainer > Literal[value=/[A-Za-z]{2,}/]",
          message: "Words the dashboard shows go in messages/ (apps/dashboard/README.md, Words).",
        },
      ],
    },
  },
]);
