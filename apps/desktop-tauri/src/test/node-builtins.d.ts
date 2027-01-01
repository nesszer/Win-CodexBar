// Minimal ambient declarations for the Node builtins used by test files.
// This workspace does not depend on @types/node; declaring only the touched
// signatures keeps tsc honest without pulling the full Node type surface.
// Delete this file if @types/node is ever added (the real declarations
// supersede these).
declare module "node:fs" {
  export function readFileSync(path: string, encoding: "utf8"): string;
  export interface Dirent {
    name: string;
    isDirectory(): boolean;
  }
  export function readdirSync(path: string, options: { withFileTypes: true }): Dirent[];
  export function mkdirSync(path: string, options?: { recursive?: boolean }): string | undefined;
  export function mkdtempSync(prefix: string): string;
  export function rmSync(path: string, options?: { recursive?: boolean; force?: boolean }): void;
  export function writeFileSync(path: string, data: string): void;
}

declare module "node:module" {
  export interface NodeRequire {
    resolve(request: string): string;
  }
  export function createRequire(filename: string): NodeRequire;
}

declare module "node:os" {
  export function tmpdir(): string;
}

declare module "node:path" {
  export function dirname(path: string): string;
  export function join(...parts: string[]): string;
  export function resolve(...parts: string[]): string;
}

declare module "node:url" {
  export function pathToFileURL(path: string): { href: string };
}

// Node 20.11+ / vite-node inject import.meta.dirname|filename; those types
// also come from @types/node, so declare the touched member here. Note:
// import.meta.url is NOT reliable under vitest's jsdom transform (it can
// resolve relative URLs against the dev-server origin) — use dirname instead.
interface ImportMeta {
  readonly dirname?: string;
}
