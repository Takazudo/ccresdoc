import { BACKEND_METHODS, actionPolicy } from "./settings-backend.mjs";

export function createMockBackend(overrides = {}) {
  const calls = [];
  const snapshot = overrides.snapshot ?? {
    settings: {
      status: "missing", revision: null, configPath: "/mock/config.toml", fileExists: false,
      authored: { schemaVersion: 3, claudeResources: true, codexResources: false, claudeDir: "~/.claude", codexDir: "~/.codex", appearanceMode: "system", themePack: "graphite", preferredPort: 4892, fallbackToFreePort: true, shortcuts: [] },
      sourceCatalog: { sources: [{ id: "legacy-claude", label: "Claude Code", enabled: true, root: "~/.claude", mount: "claude" }], presets: [] },
      effective: { claudeResources: true, codexResources: false, claudeDir: "/mock/.claude", codexDir: null, appearanceMode: "system", themePack: "graphite", preferredPort: 4892, effectivePort: 4892, fallbackToFreePort: true, shortcuts: [] },
      validation: [],
    },
    runtime: { phase: "idle", active: null },
    actions: { canSave: true, canRebase: false, canReplaceMalformed: false },
    defaults: { schemaVersion: 3, claudeResources: true, codexResources: false, claudeDir: "~/.claude", codexDir: "~/.codex", appearanceMode: "system", themePack: "graphite", preferredPort: 4892, fallbackToFreePort: true, shortcuts: [] },
    themePacks: ["graphite"],
    shortcutCatalog: { version: 1, commands: [] },
  };
  const result = (method, value) => (...args) => {
    calls.push({ method, args });
    return Promise.resolve(value);
  };
  const adapter = {
    retryLaunch: result("retryLaunch"),
    openSettings: result("openSettings"),
    getSnapshot: result("getSnapshot", snapshot),
    validateDraft: result("validateDraft", { valid: true, diagnostics: [] }),
    previewAppearance: result("previewAppearance", { appearance: { mode: "system", themePack: "graphite" } }),
    clearAppearancePreview: result("clearAppearancePreview", { appearance: { mode: "system", themePack: "graphite" } }),
    listenAppearance: result("listenAppearance", () => {}),
    saveAndApply: result("saveAndApply", { status: "saved_no_restart" }),
    rebaseStale: result("rebaseStale", { status: "saved_no_restart" }),
    replaceMalformed: result("replaceMalformed", { status: "saved_not_active" }),
    pickSourceDirectory: result("pickSourceDirectory", overrides.selection ?? null),
    openDocumentSources: result("openDocumentSources"),
    recoverDocumentSource: result("recoverDocumentSource", { status: "active" }),
    openConfigFile: result("openConfigFile"),
    revealConfigFile: result("revealConfigFile"),
    setShortcutCaptureActive: result("setShortcutCaptureActive"),
  };
  for (const method of BACKEND_METHODS) {
    if (typeof overrides[method] === "function") adapter[method] = overrides[method];
  }
  return { adapter: Object.freeze(adapter), calls, actionPolicy };
}
