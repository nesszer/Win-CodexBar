import "@testing-library/jest-dom/vitest";

import { configure } from "@testing-library/react";

// findBy* and waitFor give up after 1 s by default; on a busy machine (the full
// suite beside a cargo build) an async render can take longer, so a different
// test failed each run. Give them the same headroom as testTimeout.
configure({ asyncUtilTimeout: 5_000 });
