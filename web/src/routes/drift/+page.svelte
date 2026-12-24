<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { DataGrid, renderSnippet, type GridColumn } from '@convexio/ui/data-grid';
	import { agent } from '@convexio/ui/data-grid/features';
	import { Input } from '@convexio/ui/input';
	import { api, type Schemas } from '#lib/api/client';
	import { formatCount, formatJsonCompact } from '#lib/format';

	let drifts = $state<Schemas['DriftDto'][]>([]);
	let filter = $state('');
	let loading = $state(true);
	let errorMsg = $state<string | null>(null);

	const filtered = $derived(
		filter.trim()
			? drifts.filter((d) => `${d.entity_id} ${d.source} ${d.field_path}`.toLowerCase().includes(filter.trim().toLowerCase()))
			: drifts
	);

	const columns: GridColumn<Schemas['DriftDto']>[] = [
		{
			id: 'entity_id',
			field: 'entity_id',
			header: 'Entity',
			rowHeader: true,
			cellClass: 'font-mono text-xs',
			flex: 1.5,
			cell: ({ row }) => renderSnippet(entityLinkCell, row.original.entity_id)
		},
		{ id: 'source', field: 'source', header: 'Source', cellClass: 'font-mono text-xs', flex: 1 },
		{ id: 'field_path', field: 'field_path', header: 'Field', cellClass: 'font-mono text-xs', flex: 1.5 },
		{
			id: 'desired',
			fieldFn: (row) => formatJsonCompact(row.desired),
			header: 'Desired Spec',
			cellClass: 'font-mono text-xs',
			flex: 1.5
		},
		{
			id: 'actual',
			fieldFn: (row) => formatJsonCompact(row.actual),
			header: 'Actual Result',
			cellClass: 'font-mono text-xs',
			flex: 1.5
		}
	];

	onMount(async () => {
		try {
			const res = await api.GET('/api/v1/drifts');
			if (res.error) errorMsg = res.error.detail || 'Failed to load drifts';
			else if (res.data) drifts = res.data;
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			loading = false;
		}
	});
</script>

<div class="space-y-4">
	<div class="flex flex-wrap items-baseline justify-between gap-2">
		<h1 class="text-xl font-semibold tracking-tight">Configuration Drift</h1>
		<span class="text-xs text-muted-foreground tabular-nums">{formatCount(filtered.length)} findings</span>
	</div>

	<div data-table-toolbar class="flex items-center gap-2 rounded border border-border bg-card p-3">
		<Input bind:value={filter} placeholder="Filter by entity, source, or field…" aria-label="Filter drifts" class="max-w-xs h-8 text-sm" />
	</div>

	{#if loading}
		<p class="text-sm text-muted-foreground">Loading drift findings…</p>
	{:else if errorMsg}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">{errorMsg}</div>
	{:else if filtered.length === 0}
		<p class="text-sm text-muted-foreground">No desired-vs-actual drifts detected in the active snapshot.</p>
	{:else}
		<div class="overflow-hidden rounded border border-border bg-card">
			<DataGrid
				data={filtered}
				{columns}
				getRowId={(d) => `${d.entity_id}:${d.source}:${d.field_path}`}
				ariaLabel="Configuration drifts"
				testid="drifts-table"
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
</div>

{#snippet entityLinkCell(id: string)}
	<a href={resolve('/entities/[id]', { id })} class="inline-flex min-h-6 items-center underline underline-offset-2 hover:text-primary">{id}</a>
{/snippet}
