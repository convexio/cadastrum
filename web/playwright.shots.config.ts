import { defineConfig } from '@playwright/test';

const port = Number(process.env.MOCK_PORT || 4180);

export default defineConfig({
	testDir: './screenshots',
	testMatch: '**/*.shot.ts',
	fullyParallel: false,
	retries: 0,
	timeout: 30_000,
	use: {
		baseURL: `http://127.0.0.1:${port}`,
		viewport: { width: 1280, height: 800 },
		deviceScaleFactor: 2,
		reducedMotion: 'reduce'
	},
	webServer: {
		command: `MOCK_PORT=${port} node mock/server.mjs`,
		url: `http://127.0.0.1:${port}/healthz`,
		reuseExistingServer: !process.env.CI,
		timeout: 15_000
	}
});
