<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { DataGrid, renderSnippet, type GridColumn } from '@convexio/ui/data-grid';
	import { agent } from '@convexio/ui/data-grid/features';
	import { api, type Schemas } from '#lib/api/client';
	import { formatCount, formatTimestamp } from '#lib/format';

	let snapshot = $state<Schemas['ActiveSnapshotDto'] | null>(null);
	let imports = $state<Schemas['ImportSummaryDto'][]>([]);
	let loading = $state(true);
	let errorMsg = $state<string | null>(null);

	const importColumns: GridColumn<Schemas['ImportSummaryDto']>[] = [
		{ id: 'source', field: 'source', header: 'Source', rowHeader: true, cellClass: 'font-medium', flex: 2 },
		{ id: 'source_kind', field: 'source_kind', header: 'Connector', flex: 1 },
		{
			id: 'state',
			field: 'state',
			header: 'State',
			flex: 1,
			cell: ({ row }) => renderSnippet(stateCell, row.original)
		},
		{
			id: 'entities',
			fieldFn: (row) => countFromJson(row.counts, 'entities'),
			header: 'Entities',
			align: 'right',
			cellClass: 'tabular-nums',
			flex: 1,
			formatter: ({ value }) => formatCount(Number(value ?? 0))
		},
		{
			id: 'finished_at',
			field: 'finished_at',
			header: 'Finished',
			cellClass: 'font-mono text-xs',
			flex: 1.5,
			formatter: ({ row }) => formatTimestamp(row.original.finished_at)
		}
	];

	function countFromJson(obj: unknown, key: string): number {
		if (!obj || typeof obj !== 'object') return 0;
		const val = (obj as Record<string, unknown>)[key];
		return typeof val === 'number' ? val : 0;
	}

	onMount(async () => {
		try {
			const [snapRes, impRes] = await Promise.all([
				api.GET('/api/v1/snapshots/active'),
				api.GET('/api/v1/imports', { params: { query: { limit: 25 } } })
			]);
			if (snapRes.error) {
				if (snapRes.response.status !== 404) {
					errorMsg = snapRes.error.detail || 'Failed to load active snapshot';
				}
			} else {
				snapshot = snapRes.data ?? null;
			}
			if (!impRes.error && impRes.data) {
				imports = impRes.data;
			}
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			loading = false;
		}
	});
</script>

<div class="space-y-6">
	<div class="flex flex-wrap items-baseline justify-between gap-2">
		<h1 class="text-xl font-semibold tracking-tight">Catalog Overview</h1>
		{#if snapshot}
			<p class="text-xs text-muted-foreground font-mono">
				Snapshot #{formatCount(snapshot.number)} · Activated {formatTimestamp(snapshot.activated_at)}
			</p>
		{/if}
	</div>

	{#if loading}
		<p class="text-sm text-muted-foreground">Loading catalog state…</p>
	{:else if errorMsg}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">
			{errorMsg}
		</div>
	{:else}
		<section aria-label="Active snapshot summary" class="grid grid-cols-2 md:grid-cols-4 gap-3">
			<a href={resolve('/entities')} class="block rounded border border-border bg-card p-4 hover:border-primary/60 transition-colors">
				<div class="text-xs text-muted-foreground">Entities</div>
				<div class="mt-1 text-2xl font-semibold tabular-nums">
					{formatCount(countFromJson(snapshot?.counts, 'entities'))}
				</div>
			</a>
			<a href={resolve('/services')} class="block rounded border border-border bg-card p-4 hover:border-primary/60 transition-colors">
				<div class="text-xs text-muted-foreground">Services</div>
				<div class="mt-1 text-2xl font-semibold tabular-nums">
					{formatCount(countFromJson(snapshot?.counts, 'services'))}
				</div>
			</a>
			<a href={resolve('/drift')} class="block rounded border border-border bg-card p-4 hover:border-primary/60 transition-colors">
				<div class="text-xs text-muted-foreground">Config Drifts</div>
				<div class="mt-1 text-2xl font-semibold tabular-nums">
					{formatCount(countFromJson(snapshot?.counts, 'drifts'))}
				</div>
			</a>
			<a href={resolve('/quality')} class="block rounded border border-border bg-card p-4 hover:border-primary/60 transition-colors">
				<div class="text-xs text-muted-foreground">Quality Issues</div>
				<div class="mt-1 text-2xl font-semibold tabular-nums">
					{formatCount(countFromJson(snapshot?.counts, 'quality_issues'))}
				</div>
			</a>
		</section>

		<section class="space-y-3">
			<h2 class="text-sm font-semibold">Recent Source Imports</h2>
			{#if imports.length === 0}
				<p class="text-sm text-muted-foreground">No source imports recorded yet.</p>
			{:else}
				<div class="overflow-hidden rounded border border-border bg-card">
					<DataGrid
						data={imports}
						columns={importColumns}
						getRowId={(row) => row.id}
						ariaLabel="Recent source imports"
						testid="imports-table"
						fitColumns
						rowHeight={36}
						virtualization={false}
						containerHeight="auto"
						selectionMode="none"
						filterMode="none"
						features={[agent]}
					/>
				</div>
			{/if}
		</section>
	{/if}
</div>

{#snippet stateCell(row: Schemas['ImportSummaryDto'])}
	<Badge variant={row.state === 'accepted' || row.state === 'unchanged' ? 'secondary' : 'destructive'}>
		{row.state}
	</Badge>
{/snippet}
