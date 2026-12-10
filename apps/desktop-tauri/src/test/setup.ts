import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";

// TEMP trial: with isolate=false, Testing Library's auto-cleanup registers once.
afterEach(() => {
  cleanup();
});
