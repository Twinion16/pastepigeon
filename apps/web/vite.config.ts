import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// The Windows app embeds `dist/index.html`, `dist/app.js` and `dist/app.css`
// into the binary with include_bytes!, so the output file names must be fixed
// and must not contain content hashes. Everything is bundled into one module
// (no code-splitting) so the embedded asset set stays tiny.
export default defineConfig({
  plugins: [react()],
  base: "/",
  build: {
    target: "es2020",
    outDir: "dist",
    emptyOutDir: true,
    cssCodeSplit: false,
    assetsInlineLimit: 0,
    modulePreload: false,
    rollupOptions: {
      output: {
        inlineDynamicImports: true,
        entryFileNames: "app.js",
        chunkFileNames: "app.js",
        assetFileNames: (assetInfo) =>
          assetInfo.name && assetInfo.name.endsWith(".css") ? "app.css" : "asset[extname]",
      },
    },
  },
  test: {
    include: ["tests/**/*.test.ts"],
    environment: "node",
  },
});
