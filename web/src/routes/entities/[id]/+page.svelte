<script lang="ts">
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { Button } from '@convexio/ui/button';
	import { DataGrid, renderSnippet, type GridColumn } from '@convexio/ui/data-grid';
	import { agent } from '@convexio/ui/data-grid/features';
	import * as SegmentedControl from '@convexio/ui/segmented-control';
	import GitBranch from 'phosphor-svelte/lib/GitBranch';
	import TableIcon from 'phosphor-svelte/lib/Table';
	import { api, type Schemas } from '#lib/api/client';
	import TopologyNeighborhood from '#lib/components/TopologyNeighborhood.svelte';
	import { formatCount, formatJsonCompact, formatOrgPath } from '#lib/format';

	let detail = $state<Schemas['EntityDetailResponse'] | null>(null);
	let subgraph = $state<Schemas['SubgraphDto'] | null>(null);
	let subgraphDepth = $state(2);
	let topologyView = $state<'flow' | 'table'>('flow');
	let blast = $state<Schemas['BlastRadiusDto'] | null>(null);
	let loading = $state(true);
	let blastLoading = $state(false);
	let errorMsg = $state<string | null>(null);

	type ProvenanceRow = {
		key: string;
		value: string;
		source: string;
	};

	const allEdges = $derived(detail ? [...detail.outbound_edges, ...detail.inbound_edges] : []);
	const graphNodes = $derived<Schemas['SubgraphNodeDto'][]>(
		subgraph?.nodes.length
			? subgraph.nodes
			: detail
				? [
						{
							id: detail.entity.id,
							name: detail.entity.name,
							class: detail.entity.class,
							state: detail.entity.state,
							owner_group: detail.entity.owner_group,
							org_path: detail.entity.org_path,
							hop: 0
						}
					]
				: []
	);
	const graphEdges = $derived<Schemas['EdgeDto'][]>(subgraph ? subgraph.edges : allEdges);
	const impactedIds = $derived(new Set(blast?.affected_entities ?? []));

	const provenanceRows = $derived.by<ProvenanceRow[]>(() => {
		if (!detail) return [];
		const e = detail.entity;
		const rows: ProvenanceRow[] = [
			{ key: 'name', value: e.name, source: e.provenance['name'] ?? '—' },
			{ key: 'class', value: e.class, source: e.provenance['class'] ?? '—' },
			{ key: 'owner_group', value: e.owner_group ?? '—', source: e.owner_group_source ?? e.provenance['owner_group'] ?? '—' },
			{ key: 'org_path', value: formatOrgPath(e.org_path), source: e.provenance['org_path'] ?? '—' }
		];
		for (const [k, v] of Object.entries(e.attrs)) {
			rows.push({ key: `attr.${k}`, value: formatJsonCompact(v), source: String(e.provenance[`attr.${k}`] ?? '—') });
		}
		return rows;
	});

	const provenanceColumns: GridColumn<ProvenanceRow>[] = [
		{ id: 'key', field: 'key', header: 'Attribute', rowHeader: true, cellClass: 'font-mono text-xs', flex: 1.5 },
		{ id: 'value', field: 'value', header: 'Resolved Value', flex: 2 },
		{ id: 'source', field: 'source', header: 'Winning Source', cellClass: 'font-mono text-xs', flex: 1.5 }
	];

	const aliasColumns: GridColumn<Schemas['AliasDto']>[] = [
		{ id: 'kind', field: 'kind', header: 'Kind', cellClass: 'font-mono text-xs', flex: 1 },
		{ id: 'alias', field: 'alias', header: 'Alias', rowHeader: true, cellClass: 'font-mono text-xs', flex: 2 }
	];

	const edgeColumns: GridColumn<Schemas['EdgeDto']>[] = [
		{
			id: 'from_id',
			field: 'from_id',
			header: 'From',
			cellClass: 'font-mono text-xs',
			flex: 1.5,
			cell: ({ row }) => renderSnippet(entityLinkCell, row.original.from_id)
		},
		{ id: 'kind', field: 'kind', header: 'Relation', flex: 1 },
		{
			id: 'to_id',
			field: 'to_id',
			header: 'To',
			cellClass: 'font-mono text-xs',
			flex: 1.5,
			cell: ({ row }) => renderSnippet(entityLinkCell, row.original.to_id)
		},
		{ id: 'source', field: 'source', header: 'Source', cellClass: 'font-mono text-xs', flex: 1 }
	];

	const driftColumns: GridColumn<Schemas['DriftDto']>[] = [
		{ id: 'source', field: 'source', header: 'Source', cellClass: 'font-mono text-xs', flex: 1 },
		{ id: 'field_path', field: 'field_path', header: 'Field', rowHeader: true, cellClass: 'font-mono text-xs', flex: 1.5 },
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

	async function loadSubgraph(entityId: string, depth: number) {
		const res = await api.GET('/api/v1/entities/{id}/subgraph', {
			params: { path: { id: entityId }, query: { depth } }
		});
		if (!res.error && res.data) {
			subgraph = res.data;
		}
	}

	async function loadDetail(entityId: string) {
		loading = true;
		errorMsg = null;
		blast = null;
		subgraph = null;
		try {
			const [detailRes, sgRes] = await Promise.all([
				api.GET('/api/v1/entities/{id}', { params: { path: { id: entityId } } }),
				api.GET('/api/v1/entities/{id}/subgraph', { params: { path: { id: entityId }, query: { depth: subgraphDepth } } })
			]);
			if (detailRes.error) {
				errorMsg = detailRes.error.detail || 'Entity not found';
			} else {
				detail = detailRes.data ?? null;
			}
			if (!sgRes.error && sgRes.data) {
				subgraph = sgRes.data;
			}
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to load entity';
		} finally {
			loading = false;
		}
	}

	async function handleDepthChange(nextDepth: number) {
		subgraphDepth = nextDepth;
		if (detail) {
			await loadSubgraph(detail.entity.id, nextDepth);
		}
	}

	async function loadBlastRadius() {
		if (!detail) return;
		blastLoading = true;
		try {
			const res = await api.GET('/api/v1/entities/{id}/blast-radius', {
				params: { path: { id: detail.entity.id } }
			});
			if (!res.error && res.data) {
				blast = res.data;
			}
		} finally {
			blastLoading = false;
		}
	}

	$effect(() => {
		const id = page.params.id ?? '';
		if (id) void loadDetail(id);
	});
</script>

<div class="space-y-6">
	<div>
		<a href={resolve('/entities')} class="text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground">
			Back to Entities
		</a>
	</div>

	{#if loading}
		<p class="text-sm text-muted-foreground">Loading entity details…</p>
	{:else if errorMsg || !detail}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">
			{errorMsg ?? 'Entity not found'}
		</div>
	{:else}
		<div class="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-4">
			<div class="space-y-1">
				<div class="flex items-center gap-2">
					<h1 class="text-xl font-semibold tracking-tight">{detail.entity.name}</h1>
					<Badge variant={detail.entity.state === 'present' ? 'secondary' : 'destructive'}>{detail.entity.state}</Badge>
				</div>
				<p class="text-xs font-mono text-muted-foreground">
					{detail.entity.id} · {detail.entity.class} · {formatOrgPath(detail.entity.org_path)}
				</p>
			</div>
			<Button variant="outline" size="sm" disabled={blastLoading} onclick={loadBlastRadius}>
				{blastLoading ? 'Calculating…' : 'Compute Blast Radius'}
			</Button>
		</div>

		{#if blast}
			<section class="rounded border border-border bg-card p-4 space-y-2">
				<h2 class="text-sm font-semibold">Blast Radius</h2>
				<p class="text-xs text-muted-foreground">
					{formatCount(blast.affected_entities.length)} impacted entities · {formatCount(blast.affected_services.length)} impacted services
				</p>
				{#if blast.affected_entities.length > 0}
					<div class="flex flex-wrap gap-1.5">
						{#each blast.affected_entities as id (id)}
							<a href={resolve('/entities/[id]', { id })} class="text-xs font-mono underline underline-offset-2 hover:text-primary">
								{id}
							</a>
						{/each}
					</div>
				{/if}
			</section>
		{/if}

		<section class="space-y-2">
			<h2 class="text-sm font-semibold">Attribute Provenance</h2>
			<div class="overflow-hidden rounded border border-border bg-card">
				<DataGrid
					data={provenanceRows}
					columns={provenanceColumns}
					getRowId={(r) => r.key}
					ariaLabel="Attribute provenance"
					testid="provenance-table"
					fitColumns
					rowHeight={36}
					virtualization={false}
					containerHeight="auto"
					selectionMode="none"
					filterMode="none"
					features={[agent]}
				/>
			</div>
		</section>

		<section class="space-y-2">
			<h2 class="text-sm font-semibold">Identity Aliases ({formatCount(detail.aliases.length)})</h2>
			{#if detail.aliases.length === 0}
				<p class="text-sm text-muted-foreground">No aliases recorded.</p>
			{:else}
				<div class="overflow-hidden rounded border border-border bg-card">
					<DataGrid
						data={detail.aliases}
						columns={aliasColumns}
						getRowId={(a) => `${a.kind}:${a.alias}`}
						ariaLabel="Entity aliases"
						testid="aliases-table"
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
		</section>

		<section class="space-y-3">
			<div class="flex flex-wrap items-center justify-between gap-2">
				<h2 class="text-sm font-semibold">
					Topology Neighborhood ({formatCount(graphNodes.length)} nodes · {formatCount(graphEdges.length)} edges)
				</h2>
				{#if graphEdges.length > 0}
					<SegmentedControl.Root
						variant="outline"
						size="sm"
						aria-label="Topology view mode"
						value={topologyView}
						onValueChange={(v) => {
							if (v === 'flow' || v === 'table') topologyView = v;
						}}
					>
						<SegmentedControl.Item value="flow">
							<GitBranch class="mr-1.5 size-3.5" aria-hidden="true" />Flow
						</SegmentedControl.Item>
						<SegmentedControl.Item value="table">
							<TableIcon class="mr-1.5 size-3.5" aria-hidden="true" />Table
						</SegmentedControl.Item>
					</SegmentedControl.Root>
				{/if}
			</div>

			{#if graphEdges.length === 0}
				<p class="text-sm text-muted-foreground">No directed edges linked to this entity.</p>
			{:else if topologyView === 'flow'}
				<TopologyNeighborhood
					rootId={detail.entity.id}
					rootName={detail.entity.name}
					nodes={graphNodes}
					edges={graphEdges}
					depth={subgraphDepth}
					truncated={subgraph?.truncated ?? false}
					{impactedIds}
					onDepthChange={handleDepthChange}
				/>
			{:else}
				<div class="overflow-hidden rounded border border-border bg-card">
					<DataGrid
						data={graphEdges}
						columns={edgeColumns}
						getRowId={(e) => `${e.from_id}:${e.kind}:${e.to_id}`}
						ariaLabel="Topology edges"
						testid="edges-table"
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
		</section>

		{#if detail.drifts.length > 0}
			<section class="space-y-2">
				<h2 class="text-sm font-semibold">Configuration Drift ({formatCount(detail.drifts.length)})</h2>
				<div class="overflow-hidden rounded border border-border bg-card">
					<DataGrid
						data={detail.drifts}
						columns={driftColumns}
						getRowId={(d) => `${d.source}:${d.field_path}`}
						ariaLabel="Entity drifts"
						testid="entity-drifts-table"
						fitColumns
						rowHeight={36}
						virtualization={false}
						containerHeight="auto"
						selectionMode="none"
						filterMode="none"
						features={[agent]}
					/>
				</div>
			</section>
		{/if}
	{/if}
</div>

{#snippet entityLinkCell(id: string)}
	<a href={resolve('/entities/[id]', { id })} class="inline-flex min-h-6 items-center underline underline-offset-2 hover:text-primary">{id}</a>
{/snippet}
