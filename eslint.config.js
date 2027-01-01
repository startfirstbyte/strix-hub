// Correctness rules and limits on tangled control flow; formatting is left to the author.
// typescript-eslint needs the compiler API, which TypeScript 7 does not ship. So `typescript`
// resolves to Microsoft's TypeScript 6 API package and the `typescript7` alias runs the build.
// The alias must not be `@typescript/native`: typescript-estree declares an optional peer with that name.
import js from "@eslint/js";
import { defineConfig, globalIgnores } from "eslint/config";
import reactHooks from "eslint-plugin-react-hooks";
import globals from "globals";
import tseslint from "typescript-eslint";

export default defineConfig(
  // Build output, Rust sources and local agent files hold no frontend source.
  globalIgnores(["dist/", "target/", "src-tauri/", "crates/", ".strix/", ".claude/", ".agent/", ".share/"]),
  js.configs.recommended,
  tseslint.configs.recommended,
  {
    // `const { error, ...rest } = item` is how a field is dropped from an object.
    rules: {
      "@typescript-eslint/no-unused-vars": ["error", { ignoreRestSiblings: true }],
      "no-nested-ternary": "error",
      complexity: ["error", 15],
      "max-depth": ["error", 4],
    },
  },
  {
    files: ["src/**/*.{ts,tsx}"],
    extends: [reactHooks.configs.flat.recommended],
    languageOptions: { globals: globals.browser },
  },
  {
    // Embedded into artboards as a classic script, not an ES module.
    files: ["src/canvas-probe/**/*.js"],
    languageOptions: { sourceType: "script", globals: globals.browser },
  },
  {
    files: ["**/*.mjs"],
    languageOptions: { globals: globals.node },
  },
  {
    // `node --test` files also set up browser globals for the code under test.
    files: ["src/**/*.test.mjs"],
    languageOptions: { globals: globals.browser },
  },
);
