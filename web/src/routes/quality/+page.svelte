<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { DataGrid, renderSnippet, type GridColumn } from '@convexio/ui/data-grid';
	import { agent } from '@convexio/ui/data-grid/features';
	import { Input } from '@convexio/ui/input';
	import { api, type Schemas } from '#lib/api/client';
	import { formatCount, formatJsonCompact } from '#lib/format';

	let issues = $state<Schemas['QualityIssueDto'][]>([]);
	let filter = $state('');
	let loading = $state(true);
	let errorMsg = $state<string | null>(null);

	const filtered = $derived(
		filter.trim()
			? issues.filter((i) => `${i.source} ${i.kind} ${i.entity_id ?? ''} ${formatJsonCompact(i.detail)}`.toLowerCase().includes(filter.trim().toLowerCase()))
			: issues
	);

	const columns: GridColumn<Schemas['QualityIssueDto']>[] = [
		{
			id: 'kind',
			field: 'kind',
			header: 'Issue Kind',
			rowHeader: true,
			flex: 1.2,
			cell: ({ row }) => renderSnippet(kindCell, row.original)
		},
		{ id: 'source', field: 'source', header: 'Source', cellClass: 'font-mono text-xs', flex: 1 },
		{
			id: 'entity_id',
			field: 'entity_id',
			header: 'Entity',
			cellClass: 'font-mono text-xs',
			flex: 1.5,
			cell: ({ row }) => renderSnippet(entityLinkCell, row.original.entity_id)
		},
		{
			id: 'detail',
			fieldFn: (row) => formatJsonCompact(row.detail),
			header: 'Detail',
			cellClass: 'font-mono text-xs',
			flex: 2
		}
	];

	onMount(async () => {
		try {
			const res = await api.GET('/api/v1/quality');
			if (res.error) errorMsg = res.error.detail || 'Failed to load quality issues';
			else if (res.data) issues = res.data;
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			loading = false;
		}
	});
</script>

<div class="space-y-4">
	<div class="flex flex-wrap items-baseline justify-between gap-2">
		<h1 class="text-xl font-semibold tracking-tight">Data Quality & Ambiguities</h1>
		<span class="text-xs text-muted-foreground tabular-nums">{formatCount(filtered.length)} issues</span>
	</div>

	<div data-table-toolbar class="flex items-center gap-2 rounded border border-border bg-card p-3">
		<Input bind:value={filter} placeholder="Filter by kind, source, or detail…" aria-label="Filter quality issues" class="max-w-xs h-8 text-sm" />
	</div>

	{#if loading}
		<p class="text-sm text-muted-foreground">Loading quality report…</p>
	{:else if errorMsg}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">{errorMsg}</div>
	{:else if filtered.length === 0}
		<p class="text-sm text-muted-foreground">No data quality issues detected in the active snapshot.</p>
	{:else}
		<div class="overflow-hidden rounded border border-border bg-card">
			<DataGrid
				data={filtered}
				{columns}
				getRowId={(q, idx) => `${q.kind}:${q.source}:${idx}`}
				ariaLabel="Quality issues"
				testid="quality-table"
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

{#snippet kindCell(row: Schemas['QualityIssueDto'])}
	<Badge variant="outline">{row.kind}</Badge>
{/snippet}

{#snippet entityLinkCell(id: string | null | undefined)}
	{#if id}
		<a href={resolve('/entities/[id]', { id })} class="inline-flex min-h-6 items-center underline underline-offset-2 hover:text-primary">{id}</a>
	{:else}
		—
	{/if}
{/snippet}
