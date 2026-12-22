// Bun older than 1.5 has no `bun lint` and would run this package's lint
// script again, forever.
import { execSync } from "node:child_process";
import { readFileSync } from "node:fs";

const pin = readFileSync(new URL("../../../.bun-version", import.meta.url), "utf8").trim();

let found = "";
try {
  found = execSync("bun --version", {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  }).trim();
} catch {
  found = "";
}

function parts(version) {
  return version.split(".").map((part) => parseInt(part, 10) || 0);
}

function older(foundVersion, pinVersion) {
  const a = parts(foundVersion);
  const b = parts(pinVersion);
  for (let i = 0; i < 3; i += 1) {
    const x = a[i] || 0;
    const y = b[i] || 0;
    if (x !== y) return x < y;
  }
  return false;
}

if (!found || older(found, pin)) {
  console.error(`pnpm run lint needs Bun ${pin} or newer (found ${found || "none"}). See .bun-version.`);
  process.exit(1);
}
