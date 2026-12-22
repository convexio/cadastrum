import { defineConfig } from '@playwright/test';

const port = Number(process.env.MOCK_PORT || 4179);

export default defineConfig({
	testDir: './tests',
	testMatch: '**/*.e2e.ts',
	fullyParallel: false,
	retries: 0,
	timeout: 30_000,
	use: {
		baseURL: `http://127.0.0.1:${port}`,
		trace: 'retain-on-failure'
	},
	webServer: {
		command: `MOCK_PORT=${port} node mock/server.mjs`,
		url: `http://127.0.0.1:${port}/healthz`,
		reuseExistingServer: !process.env.CI,
		timeout: 15_000
	}
});
