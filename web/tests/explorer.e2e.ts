import { expect, test } from '@playwright/test';
import { attachErrorCollectors, auditPage, collectAuditFailures, runAxeAudit } from '@ops/ui-invariants/playwright';

const ROUTES = [
	{ path: '/', heading: 'Catalog Overview' },
	{ path: '/entities', heading: 'Entities' },
	{ path: '/entities/cmdb%2Fapp01', heading: 'app01.example.internal' },
	{ path: '/services', heading: 'Services' },
	{ path: '/drift', heading: 'Configuration Drift' },
	{ path: '/quality', heading: 'Data Quality & Ambiguities' },
	{ path: '/snapshots', heading: 'Snapshots & Diff' },
	{ path: '/changes', heading: 'Change Log' }
];

const VIEWPORTS = [
	{ name: 'desktop', width: 1440, height: 900 },
	{ name: 'tablet', width: 1024, height: 768 },
	{ name: 'mobile', width: 390, height: 844 }
];

test('all explorer routes pass runtime UI invariants and WCAG 2.2 AA axe checks in light and dark themes', async ({ page }) => {
	test.slow();
	const collectors = attachErrorCollectors(page);
	const failures: string[] = [];

	for (const theme of ['light', 'dark'] as const) {
		await page.setViewportSize({ width: 1440, height: 900 });
		await page.goto('/');
		await page.evaluate((t) => {
			localStorage.setItem('cadastrum-theme', t);
			document.documentElement.classList.toggle('dark', t === 'dark');
		}, theme);

		for (const route of ROUTES) {
			await page.goto(route.path);
			await expect(page.getByRole('heading', { level: 1 })).toContainText(route.heading);
			await page.waitForLoadState('networkidle');

			const audit = await auditPage(page);
			failures.push(...collectAuditFailures(`[${theme}] ${route.path}`, audit));

			const axeFailures = await runAxeAudit(page, {
				label: `[${theme}] ${route.path}`,
				exclude: ['.layerchart', '.svelte-flow__controls', '.svelte-flow__minimap']
			});
			failures.push(...axeFailures);
		}
	}

	expect(collectors.pageErrors).toEqual([]);
	expect(collectors.consoleErrors).toEqual([]);
	expect(collectors.serverErrors).toEqual([]);
	expect(failures).toEqual([]);
});

test('key explorer routes pass responsive layout invariants across desktop, tablet, and mobile', async ({ page }) => {
	test.slow();
	const collectors = attachErrorCollectors(page);
	const failures: string[] = [];

	for (const vp of VIEWPORTS) {
		await page.setViewportSize({ width: vp.width, height: vp.height });
		for (const path of ['/', '/entities', '/entities/cmdb%2Fapp01', '/snapshots']) {
			await page.goto(path);
			await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
			await page.waitForLoadState('networkidle');
			const audit = await auditPage(page);
			failures.push(...collectAuditFailures(`[${vp.name}] ${path}`, audit));
		}
	}

	expect(collectors.pageErrors).toEqual([]);
	expect(collectors.consoleErrors).toEqual([]);
	expect(collectors.serverErrors).toEqual([]);
	expect(failures).toEqual([]);
});

test('interactive ELK topology graph, depth switcher, table toggle, blast radius, snapshot trend chart, and token secret mark work', async ({ page }) => {
	const collectors = attachErrorCollectors(page);

	await page.setViewportSize({ width: 1440, height: 900 });
	await page.goto('/entities/cmdb%2Fapp01');
	await expect(page.getByTestId('topology-flow')).toBeVisible();
	await expect(page.locator('.svelte-flow__node')).toHaveCount(4);

	// Click a node to open the selection detail drawer and trace its path.
	await page.locator('.svelte-flow__node', { hasText: 'Payments Core' }).click();
	await expect(page.getByTestId('topology-node-detail')).toBeVisible();
	await expect(page.getByTestId('topology-node-detail')).toContainText('cmdb/svc-payments');

	// Switch hop depth from 2 hops -> 1 hop (drops 2-hop cluster node).
	await page.getByRole('radio', { name: '1 hop' }).click();
	await expect(page.locator('.svelte-flow__node')).toHaveCount(3);

	// Compute Blast Radius and verify impact overlay + badge.
	await page.getByRole('button', { name: 'Compute Blast Radius' }).click();
	await expect(page.getByText('1 impacted entities')).toBeVisible();

	// Toggle Flow -> Table view via SegmentedControl.
	await page.getByRole('radio', { name: 'Table' }).click();
	await expect(page.getByTestId('edges-table')).toBeVisible();

	// Verify Snapshot Trend Chart renders alongside Snapshot History table.
	await page.goto('/snapshots');
	await expect(page.locator('[data-slot="chart"]')).toBeVisible();

	await page.getByRole('button', { name: 'Configure reader API token' }).click();
	await expect(page.locator('input[data-agent-secret]')).toBeVisible();

	expect(collectors.pageErrors).toEqual([]);
	expect(collectors.consoleErrors).toEqual([]);
	expect(collectors.serverErrors).toEqual([]);
});
