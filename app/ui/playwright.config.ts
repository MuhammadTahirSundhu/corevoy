import { defineConfig } from '@playwright/test';

/** Three windows at a time and a new browser per group: this PC has 16 GB RAM and Chrome is hungry. */
export default defineConfig({
  testDir: 'tests/e2e', workers: 2, fullyParallel: true, timeout: 150_000, reporter: [['line']], outputDir: 'test-results',
  use: { channel: 'chrome', baseURL: 'http://127.0.0.1:5318', viewport: { width: 1366, height: 768 } },
  webServer: { command: 'npm run build:mock && npx vite preview --outDir dist-mock', url: 'http://127.0.0.1:5318', reuseExistingServer: true, timeout: 90_000 },
});
