<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { Button } from '@convexio/ui/button';
	import { DataGrid, renderSnippet, type GridColumn } from '@convexio/ui/data-grid';
	import { agent } from '@convexio/ui/data-grid/features';
	import { Input } from '@convexio/ui/input';
	import { api, type Schemas } from '#lib/api/client';
	import { formatCount, formatOrgPath } from '#lib/format';

	let entities = $state<Schemas['EntityDto'][]>([]);
	let total = $state(0);
	let loading = $state(true);
	let errorMsg = $state<string | null>(null);

	let queryText = $state('');
	let classFilter = $state('');
	let ownerFilter = $state('');

	const columns: GridColumn<Schemas['EntityDto']>[] = [
		{
			id: 'name',
			field: 'name',
			header: 'Entity',
			rowHeader: true,
			cellClass: 'font-medium',
			flex: 2,
			cell: ({ row }) => renderSnippet(nameCell, row.original)
		},
		{ id: 'class', field: 'class', header: 'Class', flex: 1 },
		{
			id: 'state',
			field: 'state',
			header: 'State',
			flex: 1,
			cell: ({ row }) => renderSnippet(stateCell, row.original)
		},
		{
			id: 'owner_group',
			field: 'owner_group',
			header: 'Owner Group',
			flex: 1.2,
			formatter: ({ row }) => row.original.owner_group ?? '—'
		},
		{
			id: 'org_path',
			fieldFn: (row) => formatOrgPath(row.org_path),
			header: 'Organization',
			cellClass: 'text-muted-foreground',
			flex: 1.5
		}
	];

	async function loadEntities() {
		loading = true;
		errorMsg = null;
		try {
			const res = await api.GET('/api/v1/entities', {
				params: {
					query: {
						q: queryText.trim() || undefined,
						class: classFilter.trim() || undefined,
						owner_group: ownerFilter.trim() || undefined,
						limit: 200
					}
				}
			});
			if (res.error) {
				errorMsg = res.error.detail || 'Failed to load entities';
			} else if (res.data) {
				entities = res.data.items;
				total = res.data.total;
			}
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			loading = false;
		}
	}

	async function applyFilters(event: SubmitEvent) {
		event.preventDefault();
		const params = new URLSearchParams();
		if (queryText.trim()) params.set('q', queryText.trim());
		if (classFilter.trim()) params.set('class', classFilter.trim());
		if (ownerFilter.trim()) params.set('owner_group', ownerFilter.trim());
		const qs = params.toString();
		await goto(qs ? `${resolve('/entities')}?${qs}` : resolve('/entities'), { replaceState: true });
		await loadEntities();
	}

	onMount(() => {
		queryText = page.url.searchParams.get('q') ?? '';
		classFilter = page.url.searchParams.get('class') ?? '';
		ownerFilter = page.url.searchParams.get('owner_group') ?? '';
		void loadEntities();
	});
</script>

<div class="space-y-4">
	<div class="flex flex-wrap items-baseline justify-between gap-2">
		<h1 class="text-xl font-semibold tracking-tight">Entities</h1>
		<span class="text-xs text-muted-foreground tabular-nums">{formatCount(total)} matching</span>
	</div>

	<form
		onsubmit={applyFilters}
		data-table-toolbar
		aria-label="Entity filters"
		class="flex flex-wrap items-center gap-2 rounded border border-border bg-card p-3"
	>
		<Input bind:value={queryText} placeholder="Search name, alias, IP, or ID…" aria-label="Search entities" class="max-w-xs h-8 text-sm" />
		<Input bind:value={classFilter} placeholder="Class (host, database…)" aria-label="Filter by class" class="max-w-44 h-8 text-sm" />
		<Input bind:value={ownerFilter} placeholder="Owner group" aria-label="Filter by owner group" class="max-w-44 h-8 text-sm" />
		<Button type="submit" size="sm" class="h-8">Filter</Button>
		{#if queryText || classFilter || ownerFilter}
			<Button
				type="button"
				variant="outline"
				size="sm"
				class="h-8"
				onclick={() => {
					queryText = '';
					classFilter = '';
					ownerFilter = '';
					void goto(resolve('/entities'), { replaceState: true });
					void loadEntities();
				}}
			>
				Reset
			</Button>
		{/if}
	</form>

	{#if loading}
		<p class="text-sm text-muted-foreground">Loading entities…</p>
	{:else if errorMsg}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">{errorMsg}</div>
	{:else if entities.length === 0}
		<p class="text-sm text-muted-foreground">No entities match the current filter.</p>
	{:else}
		<div class="overflow-hidden rounded border border-border bg-card">
			<DataGrid
				data={entities}
				{columns}
				getRowId={(row) => row.id}
				ariaLabel="Catalog entities"
				testid="entities-table"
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

{#snippet nameCell(row: Schemas['EntityDto'])}
	<a href={resolve('/entities/[id]', { id: row.id })} class="inline-flex min-h-6 items-center underline underline-offset-2 hover:text-primary">
		{row.name}
	</a>
{/snippet}

{#snippet stateCell(row: Schemas['EntityDto'])}
	<Badge variant={row.state === 'present' ? 'secondary' : 'destructive'}>{row.state}</Badge>
{/snippet}
