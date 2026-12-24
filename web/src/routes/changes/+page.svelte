<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { DataGrid, renderSnippet, type GridColumn } from '@convexio/ui/data-grid';
	import { agent } from '@convexio/ui/data-grid/features';
	import { Input } from '@convexio/ui/input';
	import { api, type Schemas } from '#lib/api/client';
	import { formatCount, formatJsonCompact, formatTimestamp } from '#lib/format';

	let changes = $state<Schemas['ChangeDto'][]>([]);
	let filter = $state('');
	let loading = $state(true);
	let errorMsg = $state<string | null>(null);

	const filtered = $derived(
		filter.trim()
			? changes.filter((c) => `${c.entity_id} ${c.change_kind} ${c.old_state ?? ''} ${c.new_state ?? ''}`.toLowerCase().includes(filter.trim().toLowerCase()))
			: changes
	);

	const columns: GridColumn<Schemas['ChangeDto']>[] = [
		{
			id: 'changed_at',
			field: 'changed_at',
			header: 'Timestamp',
			cellClass: 'font-mono text-xs',
			flex: 1.5,
			formatter: ({ row }) => formatTimestamp(row.original.changed_at)
		},
		{
			id: 'change_kind',
			field: 'change_kind',
			header: 'Change',
			flex: 1,
			cell: ({ row }) => renderSnippet(changeKindCell, row.original)
		},
		{
			id: 'entity_id',
			field: 'entity_id',
			header: 'Entity',
			rowHeader: true,
			cellClass: 'font-mono text-xs',
			flex: 1.5,
			cell: ({ row }) => renderSnippet(entityLinkCell, row.original.entity_id)
		},
		{
			id: 'transition',
			fieldFn: (row) => `${row.old_state ?? '—'} → ${row.new_state ?? '—'}`,
			header: 'State Transition',
			cellClass: 'font-mono text-xs',
			flex: 1.5
		},
		{
			id: 'diff',
			fieldFn: (row) => formatJsonCompact(row.diff),
			header: 'Attribute Diff',
			cellClass: 'font-mono text-xs',
			flex: 2
		}
	];

	onMount(async () => {
		try {
			const res = await api.GET('/api/v1/changes', { params: { query: { limit: 200 } } });
			if (res.error) errorMsg = res.error.detail || 'Failed to load change log';
			else if (res.data) changes = res.data;
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			loading = false;
		}
	});
</script>

<div class="space-y-4">
	<div class="flex flex-wrap items-baseline justify-between gap-2">
		<h1 class="text-xl font-semibold tracking-tight">Change Log</h1>
		<span class="text-xs text-muted-foreground tabular-nums">{formatCount(filtered.length)} transitions</span>
	</div>

	<div data-table-toolbar class="flex items-center gap-2 rounded border border-border bg-card p-3">
		<Input bind:value={filter} placeholder="Filter by entity or change kind…" aria-label="Filter changes" class="max-w-xs h-8 text-sm" />
	</div>

	{#if loading}
		<p class="text-sm text-muted-foreground">Loading change log…</p>
	{:else if errorMsg}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">{errorMsg}</div>
	{:else if filtered.length === 0}
		<p class="text-sm text-muted-foreground">No catalog entity transitions recorded.</p>
	{:else}
		<div class="overflow-hidden rounded border border-border bg-card">
			<DataGrid
				data={filtered}
				{columns}
				getRowId={(c) => String(c.id)}
				ariaLabel="Catalog change log"
				testid="changes-table"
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

{#snippet changeKindCell(row: Schemas['ChangeDto'])}
	<Badge variant={row.change_kind === 'removed' ? 'destructive' : 'secondary'}>{row.change_kind}</Badge>
{/snippet}

{#snippet entityLinkCell(id: string)}
	<a href={resolve('/entities/[id]', { id })} class="inline-flex min-h-6 items-center underline underline-offset-2 hover:text-primary">{id}</a>
{/snippet}
