import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';

/** The same content policy as in src-tauri/tauri.conf.json, so the browser tests run under it. */
const csp = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 5317, strictPort: true, host: '127.0.0.1' },
  preview: { port: 5318, strictPort: true, host: '127.0.0.1', headers: { 'content-security-policy': csp } },
  build: { target: 'chrome120', assetsInlineLimit: 0, chunkSizeWarningLimit: 700, sourcemap: false },
});
