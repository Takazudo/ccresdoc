// Audited published-toolchain tuple for the app and the compatibility probe.
// These values are written by hand after registry review; validators compare
// manifests, lockfiles and installed trees against them, never against
// values read back from the manifests themselves.

export const ZFB_VERSION = "9.2.0";
export const ZUDO_DOC_VERSION = "17.0.2";
export const PACKAGE_MANAGER = "pnpm@12.26.0";
export const NODE_ENGINE = ">=26.15.0";
export const PNPM_ENGINE = ">=12.0.0";
export const MINIMUM_RELEASE_AGE = 1440;
// pnpm 11+ `allowBuilds` decisions; every other build script stays unreviewed and fails install.
export const ALLOW_BUILDS = Object.freeze({ esbuild: false });

export const NATIVE_CARRIERS = Object.freeze({
  "darwin-arm64": "@takazudo/zfb-darwin-arm64",
  "darwin-x64": "@takazudo/zfb-darwin-x64",
  "linux-arm64": "@takazudo/zfb-linux-arm64-gnu",
  "linux-x64": "@takazudo/zfb-linux-x64-gnu",
  "win32-x64": "@takazudo/zfb-win32-x64-msvc",
});

export const RUNTIME_DEPENDENCIES = Object.freeze({
  "@takazudo/zfb": ZFB_VERSION,
  "@takazudo/zfb-md-wasm": ZFB_VERSION,
  "@takazudo/zfb-runtime": ZFB_VERSION,
  "@takazudo/zudo-doc": ZUDO_DOC_VERSION,
  katex: "0.19.1",
  zod: "4.6.7",
});

export const CARRIER_DEPENDENCIES = Object.freeze(
  Object.fromEntries(Object.values(NATIVE_CARRIERS).map((name) => [name, ZFB_VERSION])),
);

export const APP_DEV_DEPENDENCIES = Object.freeze({
  "happy-dom": "21.0.4",
  playwright: "1.62.1",
  typescript: "5.9.2",
  vite: "8.3.7",
  vitest: "4.1.12",
});

export const PROBE_DEV_DEPENDENCIES = Object.freeze({
  typescript: "5.9.2",
});

// Exempt only the exact audited first-party tuple (9.2.0/17.0.2) from the
// 1440-minute release-age window, retaining the age gate for all other
// dependencies; a future audited bump can then land without waiting a day.
export const RELEASE_AGE_EXCLUDES = Object.freeze([
  ...Object.keys(RUNTIME_DEPENDENCIES)
    .filter((name) => name.startsWith("@takazudo/zfb"))
    .map((name) => `${name}@${ZFB_VERSION}`),
  ...Object.values(NATIVE_CARRIERS).map((name) => `${name}@${ZFB_VERSION}`),
  `@takazudo/zfb-slugify@${ZFB_VERSION}`,
  `@takazudo/zudo-doc@${ZUDO_DOC_VERSION}`,
]);

// zudo-doc dependencies reachable from the package exports the app imports
// (route-context -> extract-headings -> parse5). Every other zudo-doc
// dependency serves its Node CLI or disabled plugins and is not staged.
export const ZUDO_DOC_RUNTIME_DEPENDENCIES = Object.freeze(["parse5"]);

// Packages a migrated scope must not declare directly.
export const FORBIDDEN_DIRECT_DEPENDENCIES = Object.freeze([
  "@takazudo/zfb-adapter-cloudflare",
  "@tailwindcss/vite",
  "@types/react",
  "clsx",
  "gray-matter",
  "mermaid",
  "preact",
  "preact-render-to-string",
  "remark-cjk-friendly",
  "remark-directive",
  "tailwindcss",
]);

export const SCOPES = Object.freeze({
  app: {
    name: "@ccresdoc/app",
    sections: {
      dependencies: RUNTIME_DEPENDENCIES,
      optionalDependencies: CARRIER_DEPENDENCIES,
      devDependencies: APP_DEV_DEPENDENCIES,
    },
    // zudo-doc 17 ships host-controlled Search commands and a disabled ZDTP
    // gate, so the app consumes the unpatched upstream package too.
    patches: [],
  },
  probe: {
    name: "@ccresdoc/node-free-latest-probe",
    sections: {
      dependencies: RUNTIME_DEPENDENCIES,
      optionalDependencies: CARRIER_DEPENDENCIES,
      devDependencies: PROBE_DEV_DEPENDENCIES,
    },
    patches: [],
  },
});
