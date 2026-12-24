<script lang="ts">
	import { onMount } from 'svelte';
	import { DataGrid, type GridColumn } from '@convexio/ui/data-grid';
	import { agent } from '@convexio/ui/data-grid/features';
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

	const columns: GridColumn<Schemas['ServiceDto']>[] = [
		{
			id: 'name',
			field: 'name',
			header: 'Service',
			rowHeader: true,
			cellClass: 'font-medium',
			flex: 2,
			formatter: ({ value }) => (value ? String(value) : '—')
		},
		{
			id: 'criticality',
			field: 'criticality',
			header: 'Criticality',
			align: 'right',
			flex: 1,
			formatter: ({ row }) =>
				row.original.criticality !== null && row.original.criticality !== undefined ? `Tier ${row.original.criticality}` : '—'
		},
		{
			id: 'hours',
			field: 'hours',
			header: 'Hours',
			flex: 1,
			formatter: ({ value }) => (value ? String(value) : '—')
		},
		{
			id: 'owner_group',
			field: 'owner_group',
			header: 'Owner Group',
			flex: 1.2,
			formatter: ({ value }) => (value ? String(value) : '—')
		},
		{
			id: 'itsm_ref',
			field: 'itsm_ref',
			header: 'ITSM Ref',
			cellClass: 'font-mono text-xs',
			flex: 1.2,
			formatter: ({ value }) => (value ? String(value) : '—')
		},
		{
			id: 'org_path',
			fieldFn: (row) => formatOrgPath(row.org_path),
			header: 'Organization',
			cellClass: 'text-muted-foreground',
			flex: 1.5
		}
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
		<div class="overflow-hidden rounded border border-border bg-card">
			<DataGrid
				data={filtered}
				{columns}
				getRowId={(s) => s.id}
				ariaLabel="Catalog services"
				testid="services-table"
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
