<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { DataTable, type TableColumn } from '@convexio/ui/data-table';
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

	const columns: TableColumn<Schemas['DriftDto']>[] = [
		{ id: 'entity_id', header: 'Entity', rowHeader: true, class: 'font-mono text-xs' },
		{ id: 'source', header: 'Source', class: 'font-mono text-xs' },
		{ id: 'field_path', header: 'Field', class: 'font-mono text-xs' },
		{ id: 'desired', header: 'Desired Spec', class: 'font-mono text-xs' },
		{ id: 'actual', header: 'Actual Result', class: 'font-mono text-xs' }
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
		<DataTable rows={filtered} {columns} getRowId={(d) => `${d.entity_id}:${d.source}:${d.field_path}`} label="Configuration drifts" testid="drifts-table">
			{#snippet cell(row, col, text)}
				{#if col.id === 'entity_id'}
					<a href={resolve('/entities/[id]', { id: row.entity_id })} class="underline underline-offset-2 hover:text-primary">{row.entity_id}</a>
				{:else if col.id === 'desired'}
					{formatJsonCompact(row.desired)}
				{:else if col.id === 'actual'}
					{formatJsonCompact(row.actual)}
				{:else}
					{text}
				{/if}
			{/snippet}
		</DataTable>
	{/if}
</div>
