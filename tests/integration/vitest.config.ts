import { cloudflareTest } from "@cloudflare/vitest-pool-workers";
import { defineConfig } from "vitest/config";
import path from "path";

const root = __dirname;

// TUNFETCH_BENCH=1 runs only the benchmarks (bench/*.bench.test.ts); the
// normal run excludes them.
const bench = process.env.TUNFETCH_BENCH === "1";

export default defineConfig({
  root,
  plugins: [
    cloudflareTest({
      wrangler: { configPath: path.join(root, "./wrangler.jsonc") },
      miniflare: {
        // Allow workerd to connect to localhost (for httpbin container)
        outgoing: {
          allow: ["localhost", "127.0.0.1"],
        },
      },
    }),
  ],
  test: {
    include: bench ? ["./bench/**/*.bench.test.ts"] : ["./**/*.test.ts"],
    exclude: bench ? [] : ["./bench/**", "**/node_modules/**"],
    globalSetup: [path.join(root, "./global-setup.ts")],
    // Every suite runs for several modes (proxied TLS, TLS-in-TLS) and some
    // cases hit httpbin's /delay endpoints; the 5s default is too tight.
    // Benchmarks are long sequential timing loops.
    testTimeout: bench ? 600_000 : 15_000,
    hookTimeout: 30_000,
  },
});
