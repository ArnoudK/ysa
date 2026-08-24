import { defineConfig } from "vite-plus";

export default defineConfig({
  pack: {
    entry: "src/extension.ts",
    format: "cjs",
    fixedExtension: false,
    outDir: "out",
    sourcemap: true,
    minify: true,
    target: "es2024",
    deps: {
      neverBundle: ["vscode"],
      onlyBundle: false,
    },
  },
});
