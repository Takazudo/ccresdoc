import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import test from "node:test";
import { pathToFileURL } from "node:url";
import { createMockBackend } from "./settings-backend.mock.mjs";
import { cloneDraft, createSettingsEditor, DEFAULT_DRAFT, displayShortcutBinding, FIELDS, portableBindingFromKeyEvent } from "./settings-shell.mjs";

test("app-setting defaults match schema v3 while source catalog is managed separately", () => {
  assert.deepEqual(DEFAULT_DRAFT, {
    schemaVersion: 3,
    claudeResources: true,
    codexResources: false,
    claudeDir: "~/.claude",
    codexDir: "~/.codex",
    appearanceMode: "system",
    themePack: "graphite",
    preferredPort: 4892,
    fallbackToFreePort: true,
    shortcuts: [],
  });
  assert.deepEqual(FIELDS.slice(0, 4), ["appearanceMode", "themePack", "preferredPort", "fallbackToFreePort"]);
  assert.equal(FIELDS.at(-1), "shortcuts");
});

test("shortcut drafts deep-clone binding arrays and key events use neutral Mod storage", () => {
  const source = { ...DEFAULT_DRAFT, shortcuts: [{ commandId: "back", bindings: ["Mod+["] }] };
  const draft = cloneDraft(source);
  draft.shortcuts[0].bindings.push("Mod+B");
  assert.deepEqual(source.shortcuts[0].bindings, ["Mod+["]);
  assert.deepEqual(portableBindingFromKeyEvent({ key: "b", ctrlKey: true }), { kind: "binding", binding: "Mod+B" });
  assert.deepEqual(portableBindingFromKeyEvent({ key: "q" }), { kind: "invalid", message: "Bare printable keys are not supported. Add Command or Control." });
  assert.deepEqual(portableBindingFromKeyEvent({ key: "Shift", shiftKey: true }), { kind: "modifier" });
  assert.deepEqual(portableBindingFromKeyEvent({ key: "Escape" }), { kind: "cancel" });
  assert.deepEqual(portableBindingFromKeyEvent({ key: "+", ctrlKey: true, shiftKey: true }), { kind: "binding", binding: "Mod+Shift+=" });
  assert.deepEqual(portableBindingFromKeyEvent({ key: "k", ctrlKey: true, altKey: true, getModifierState: (name) => name === "AltGraph" }), { kind: "invalid", message: "AltGraph cannot be used as an app shortcut." });
  assert.equal(displayShortcutBinding("Mod+Shift+K", { macos: true }), "⌘⇧K");
  assert.equal(displayShortcutBinding("Mod+Shift+K"), "Control+Shift+K");
});

test("Settings links to the article and keeps bounded native recovery", async () => {
  const html = await readFile(new URL("./settings.html", import.meta.url), "utf8");
  assert.match(html, /id="source-summary"/);
  assert.match(html, /id="open-document-sources"/);
  assert.match(html, /id="source-recovery"/);
  assert.match(html, /id="recovery-disable"/);
  assert.match(html, /id="recovery-replace"/);
  assert.doesNotMatch(html, /id="claude-resources"|id="codex-resources"|id="claude-dir"|id="codex-dir"/);
  assert.match(html, /id="shortcut-groups"/);
  assert.match(html, /id="shortcut-live"[^>]+aria-live="polite"/);
});

// Save-press race (#349). Guards: a Save press that lands while the
// per-keystroke validation of Preferred port is still pending is not lost,
// and an invalid value still blocks Save with a visible reason.
// Level: DOM (happy-dom, real settings.html and editor). Tier: CI gate.
async function openEditor(validateDraft) {
  const require = createRequire(new URL("../../app/package.json", import.meta.url));
  const { Window } = await import(pathToFileURL(require.resolve("happy-dom")).href);
  const window = new Window({ url: "http://localhost/settings.html" });
  const html = await readFile(new URL("./settings.html", import.meta.url), "utf8");
  window.document.write(html.replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, ""));
  const mock = createMockBackend({ validateDraft });
  const editor = createSettingsEditor({ document: window.document, window, backend: mock.adapter });
  await editor.load();
  const saves = () => mock.calls.filter((call) => call.method === "saveAndApply");
  return { window, document: window.document, editor, saves };
}

function deferredValidation(results) {
  const pending = [];
  let initial = true;
  const validateDraft = () => {
    if (initial) { initial = false; return Promise.resolve({ valid: true, diagnostics: [] }); }
    return new Promise((resolve) => pending.push(resolve));
  };
  const settle = async () => { for (const resolve of pending.splice(0)) resolve(results.shift()); await new Promise((done) => setTimeout(done, 0)); };
  return { validateDraft, settle };
}

test("a Save press during pending port validation submits once validation settles", async () => {
  const validation = deferredValidation([{ valid: true, diagnostics: [] }]);
  const { window, document, saves } = await openEditor(validation.validateDraft);
  try {
    const port = document.getElementById("preferred-port");
    port.value = "4900";
    port.dispatchEvent(new window.Event("input", { bubbles: true }));
    document.getElementById("save-settings").click();
    await new Promise((done) => setTimeout(done, 0));
    assert.equal(saves().length, 0, "nothing is saved before the draft is validated");
    const save = document.getElementById("save-settings");
    assert.equal(save.disabled, false, "Save stays pressable while validation runs");
    assert.equal(save.getAttribute("aria-busy"), "true");
    assert.match(document.getElementById("operation-status").textContent, /Save will follow/);
    await validation.settle();
    assert.equal(saves().length, 1, "the pending press submits exactly once");
    assert.equal(saves()[0].args[0].preferredPort, 4900);
  } finally {
    window.close();
  }
});

test("an invalid port still blocks a pending Save press and says why", async () => {
  const reason = "Preferred port must be between 1024 and 65535.";
  const validation = deferredValidation([{ valid: false, diagnostics: [{ field: "server.preferred_port", blocking: true, message: reason }] }]);
  const { window, document, saves } = await openEditor(validation.validateDraft);
  try {
    const port = document.getElementById("preferred-port");
    port.value = "80";
    port.dispatchEvent(new window.Event("input", { bubbles: true }));
    document.getElementById("settings-form").dispatchEvent(new window.Event("submit", { cancelable: true }));
    await validation.settle();
    assert.equal(saves().length, 0);
    assert.equal(document.getElementById("save-settings").disabled, true);
    assert.match(document.getElementById("preferred-port-error").textContent, /between 1024 and 65535/);
    const message = document.getElementById("global-message");
    assert.equal(message.hidden, false);
    assert.match(message.textContent, /not saved/i);
  } finally {
    window.close();
  }
});
