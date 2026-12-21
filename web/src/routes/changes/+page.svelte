<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { DataTable, type TableColumn } from '@convexio/ui/data-table';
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

	const columns: TableColumn<Schemas['ChangeDto']>[] = [
		{ id: 'changed_at', header: 'Timestamp', class: 'font-mono text-xs' },
		{ id: 'change_kind', header: 'Change' },
		{ id: 'entity_id', header: 'Entity', rowHeader: true, class: 'font-mono text-xs' },
		{ id: 'transition', header: 'State Transition', class: 'font-mono text-xs' },
		{ id: 'diff', header: 'Attribute Diff', class: 'font-mono text-xs' }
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
		<DataTable rows={filtered} {columns} getRowId={(c) => String(c.id)} label="Catalog change log" testid="changes-table">
			{#snippet cell(row, col, text)}
				{#if col.id === 'changed_at'}
					{formatTimestamp(row.changed_at)}
				{:else if col.id === 'change_kind'}
					<Badge variant={row.change_kind === 'removed' ? 'destructive' : 'secondary'}>{row.change_kind}</Badge>
				{:else if col.id === 'entity_id'}
					<a href={resolve('/entities/[id]', { id: row.entity_id })} class="underline underline-offset-2 hover:text-primary">{row.entity_id}</a>
				{:else if col.id === 'transition'}
					{row.old_state ?? '—'} → {row.new_state ?? '—'}
				{:else if col.id === 'diff'}
					{formatJsonCompact(row.diff)}
				{:else}
					{text}
				{/if}
			{/snippet}
		</DataTable>
	{/if}
</div>
