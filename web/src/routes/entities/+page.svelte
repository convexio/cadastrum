<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { Button } from '@convexio/ui/button';
	import { DataTable, type TableColumn } from '@convexio/ui/data-table';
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

	const columns: TableColumn<Schemas['EntityDto']>[] = [
		{ id: 'name', header: 'Entity', rowHeader: true, class: 'font-medium' },
		{ id: 'class', header: 'Class' },
		{ id: 'state', header: 'State' },
		{ id: 'owner_group', header: 'Owner Group' },
		{ id: 'org_path', header: 'Organization' }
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
		<DataTable rows={entities} {columns} getRowId={(row) => row.id} label="Catalog entities" testid="entities-table">
			{#snippet cell(row, col, text)}
				{#if col.id === 'name'}
					<a href={resolve('/entities/[id]', { id: row.id })} class="underline underline-offset-2 hover:text-primary">
						{row.name}
					</a>
				{:else if col.id === 'state'}
					<Badge variant={row.state === 'present' ? 'secondary' : 'destructive'}>{row.state}</Badge>
				{:else if col.id === 'owner_group'}
					{row.owner_group ?? '—'}
				{:else if col.id === 'org_path'}
					<span class="text-muted-foreground">{formatOrgPath(row.org_path)}</span>
				{:else}
					{text}
				{/if}
			{/snippet}
		</DataTable>
	{/if}
</div>
