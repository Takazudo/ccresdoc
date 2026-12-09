import { defineConfig } from "vitest/config";
import { fileURLToPath } from "node:url";

export default defineConfig({
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
      // zfb resolves this bare specifier itself; Vite needs the package path.
      "zfb/config": "@takazudo/zfb/config",
    },
  },
  oxc: {
    jsx: {
      runtime: "automatic",
      importSource: "@takazudo/zfb/zudo-react",
    },
  },
  test: {
    environment: "happy-dom",
    // Node 25+ enables its own Web Storage; its `localStorage` global (undefined
    // without --localstorage-file) shadows happy-dom's. Tests use the DOM's.
    execArgv: ["--no-experimental-webstorage"],
    setupFiles: ["./test/setup.ts"],
    include: ["test/**/*.test.{ts,tsx}"],
    clearMocks: true,
    restoreMocks: true,
  },
});
