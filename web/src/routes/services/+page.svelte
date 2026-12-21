<script lang="ts">
	import { onMount } from 'svelte';
	import { DataTable, type TableColumn } from '@convexio/ui/data-table';
	import { Input } from '@convexio/ui/input';
	import { api, type Schemas } from '#lib/api/client';
	import { formatCount, formatOrgPath } from '#lib/format';

	let services = $state<Schemas['ServiceDto'][]>([]);
	let filter = $state('');
	let loading = $state(true);
	let errorMsg = $state<string | null>(null);

	const filtered = $derived(
		filter.trim()
			? services.filter((s) =>
					`${s.name} ${s.owner_group ?? ''} ${s.itsm_ref ?? ''} ${s.org_path.join(' ')}`.toLowerCase().includes(filter.trim().toLowerCase())
				)
			: services
	);

	const columns: TableColumn<Schemas['ServiceDto']>[] = [
		{ id: 'name', header: 'Service', rowHeader: true, class: 'font-medium' },
		{ id: 'criticality', header: 'Criticality', align: 'end' },
		{ id: 'hours', header: 'Hours' },
		{ id: 'owner_group', header: 'Owner Group' },
		{ id: 'itsm_ref', header: 'ITSM Ref', class: 'font-mono text-xs' },
		{ id: 'org_path', header: 'Organization' }
	];

	onMount(async () => {
		try {
			const res = await api.GET('/api/v1/services');
			if (res.error) errorMsg = res.error.detail || 'Failed to load services';
			else if (res.data) services = res.data;
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			loading = false;
		}
	});
</script>

<div class="space-y-4">
	<div class="flex flex-wrap items-baseline justify-between gap-2">
		<h1 class="text-xl font-semibold tracking-tight">Services</h1>
		<span class="text-xs text-muted-foreground tabular-nums">{formatCount(filtered.length)} services</span>
	</div>

	<div data-table-toolbar class="flex items-center gap-2 rounded border border-border bg-card p-3">
		<Input bind:value={filter} placeholder="Filter services…" aria-label="Filter services" class="max-w-xs h-8 text-sm" />
	</div>

	{#if loading}
		<p class="text-sm text-muted-foreground">Loading services…</p>
	{:else if errorMsg}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">{errorMsg}</div>
	{:else if filtered.length === 0}
		<p class="text-sm text-muted-foreground">No services recorded.</p>
	{:else}
		<DataTable rows={filtered} {columns} getRowId={(s) => s.id} label="Catalog services" testid="services-table">
			{#snippet cell(row, col, text)}
				{#if col.id === 'criticality'}
					{row.criticality !== null && row.criticality !== undefined ? `Tier ${row.criticality}` : '—'}
				{:else if col.id === 'org_path'}
					<span class="text-muted-foreground">{formatOrgPath(row.org_path)}</span>
				{:else}
					{text || '—'}
				{/if}
			{/snippet}
		</DataTable>
	{/if}
</div>
