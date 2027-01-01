// @vitest-environment node
import { describe, expect, it } from "vitest";
import { createRequire } from "node:module";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

interface SentryGlobCore {
  globFiles(
    patterns: string | string[],
    options?: { cwd?: string; ignore?: string[] },
  ): Promise<string[]>;
}

interface SentryUploadFilterModule {
  createUploadFilter(options: {
    sourcemaps?: { assets?: string[]; ignore?: string[] };
  }): (filePath: string) => boolean;
}

const desktopDir = resolve(import.meta.dirname ?? ".", "..", "..");
const desktopRequire = createRequire(join(desktopDir, "package.json"));
const vitePluginPkgPath = desktopRequire.resolve("@sentry/vite-plugin/package.json");
const vitePluginRequire = createRequire(vitePluginPkgPath);
const bundlerPkgPath = vitePluginRequire.resolve("@sentry/bundler-plugins/package.json");
const bundlerDir = dirname(bundlerPkgPath);

describe("Sentry bundler glob integration", () => {
  it("globs and filters sourcemap assets without throwing on the pinned glob", async () => {
    const core: SentryGlobCore = await import(
      pathToFileURL(join(bundlerDir, "build/esm/core/index.js")).href
    );
    const uploadFilterModule: SentryUploadFilterModule = await import(
      pathToFileURL(join(bundlerDir, "build/esm/core/upload-filter.js")).href
    );

    const temp = mkdtempSync(join(tmpdir(), "codexbar-sentry-glob-"));
    try {
      mkdirSync(join(temp, "nested"), { recursive: true });
      mkdirSync(join(temp, "ignored"), { recursive: true });
      writeFileSync(join(temp, "app.js.map"), "{}");
      writeFileSync(join(temp, "nested", "chunk.js.map"), "{}");
      writeFileSync(join(temp, "ignored", "skip.js.map"), "{}");

      const found = await core.globFiles("**/*.map", {
        cwd: temp,
        ignore: ["ignored/**"],
      });
      expect([...found].sort()).toEqual(
        [join(temp, "app.js.map"), join(temp, "nested", "chunk.js.map")].sort(),
      );

      const tempGlob = temp.replace(/\\/g, "/");
      const shouldUpload = uploadFilterModule.createUploadFilter({
        sourcemaps: {
          assets: [`${tempGlob}/**/*.map`],
          ignore: [`${tempGlob}/ignored/**`],
        },
      });
      expect(shouldUpload(join(temp, "app.js.map"))).toBe(true);
      expect(shouldUpload(join(temp, "nested", "chunk.js.map"))).toBe(true);
      expect(shouldUpload(join(temp, "ignored", "skip.js.map"))).toBe(false);
    } finally {
      rmSync(temp, { recursive: true, force: true });
    }
  });
});
