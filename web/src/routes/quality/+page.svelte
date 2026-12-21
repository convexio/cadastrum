<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { DataTable, type TableColumn } from '@convexio/ui/data-table';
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

	const columns: TableColumn<Schemas['QualityIssueDto']>[] = [
		{ id: 'kind', header: 'Issue Kind', rowHeader: true },
		{ id: 'source', header: 'Source', class: 'font-mono text-xs' },
		{ id: 'entity_id', header: 'Entity', class: 'font-mono text-xs' },
		{ id: 'detail', header: 'Detail', class: 'font-mono text-xs' }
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
		<DataTable rows={filtered} {columns} getRowId={(q, idx) => `${q.kind}:${q.source}:${idx}`} label="Quality issues" testid="quality-table">
			{#snippet cell(row, col, text)}
				{#if col.id === 'kind'}
					<Badge variant="outline">{row.kind}</Badge>
				{:else if col.id === 'entity_id'}
					{#if row.entity_id}
						<a href={resolve('/entities/[id]', { id: row.entity_id })} class="underline underline-offset-2 hover:text-primary">{row.entity_id}</a>
					{:else}
						—
					{/if}
				{:else if col.id === 'detail'}
					{formatJsonCompact(row.detail)}
				{:else}
					{text}
				{/if}
			{/snippet}
		</DataTable>
	{/if}
</div>
