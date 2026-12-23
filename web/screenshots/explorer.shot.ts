import { mkdirSync } from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';

const OUT_DIR = path.resolve(import.meta.dirname, '../../site/static/shots');

interface ShotSpec {
	name: string;
	route: string;
	heading: string;
	ready?: (page: Page) => Promise<void>;
}

const SHOTS: ShotSpec[] = [
	{
		name: 'entity-provenance',
		route: '/entities/cmdb%2Fapp01',
		heading: 'app01.example.internal',
		ready: async (page) => {
			await expect(page.getByTestId('topology-flow')).toBeVisible();
			await expect(page.locator('.svelte-flow__node')).toHaveCount(4);
		}
	},
	{
		name: 'entity-topology',
		route: '/entities/cmdb%2Fapp01',
		heading: 'app01.example.internal',
		ready: async (page) => {
			await expect(page.getByTestId('topology-flow')).toBeVisible();
			await expect(page.locator('.svelte-flow__node')).toHaveCount(4);
			await page.locator('.svelte-flow__node', { hasText: 'Payments Core' }).click();
			await expect(page.getByTestId('topology-node-detail')).toBeVisible();
			await page.getByRole('heading', { name: /Topology Neighborhood/i }).scrollIntoViewIfNeeded();
		}
	},
	{
		name: 'snapshots',
		route: '/snapshots',
		heading: 'Snapshots & Diff',
		ready: async (page) => {
			await expect(page.locator('[data-slot="chart"]')).toBeVisible();
		}
	},
	{
		name: 'drift',
		route: '/drift',
		heading: 'Configuration Drift'
	}
];

for (const spec of SHOTS) {
	test(spec.name, async ({ page }) => {
		mkdirSync(OUT_DIR, { recursive: true });
		for (const theme of ['light', 'dark'] as const) {
			await page.emulateMedia({ colorScheme: theme });
			await page.goto(spec.route);
			await page.evaluate((t) => {
				localStorage.setItem('cadastrum-theme', t);
				document.documentElement.classList.toggle('dark', t === 'dark');
			}, theme);
			await expect(page.getByRole('heading', { level: 1 })).toContainText(spec.heading);
			await page.waitForLoadState('networkidle');
			if (spec.ready) {
				await spec.ready(page);
			}
			await page.evaluate(() => document.fonts.ready);
			await page.screenshot({
				path: path.join(OUT_DIR, `${spec.name}.${theme}.png`),
				animations: 'disabled'
			});
		}
	});
}
