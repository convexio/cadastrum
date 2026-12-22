<script lang="ts">
	import type { EdgeTypes, NodeTypes } from '@xyflow/svelte';
	import type { ELK } from 'elkjs/lib/elk-api';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { Button } from '@convexio/ui/button';
	import { FlowCanvas, setFlowEdgeEvents } from '@convexio/ui/flow';
	import {
		buildPartitionedElkGraph,
		readPartitionedLayout,
		type PartitionedLayout
	} from '@convexio/ui/flow/layout';
	import * as SegmentedControl from '@convexio/ui/segmented-control';
	import { formatOrgPath } from '#lib/format';
	import EntityNodeCard from './topology/EntityNodeCard.svelte';
	import TopologyEdge from './topology/TopologyEdge.svelte';
	import {
		RELATION_LEGEND,
		buildEntityFlowInputs,
		toEntityFlowElements,
		type EdgeDto,
		type EntityFlowEdgeInput,
		type EntityFlowNodeInput,
		type SubgraphNodeDto
	} from './topology/types';

	let {
		rootId,
		rootName,
		nodes,
		edges,
		depth = 2,
		truncated = false,
		impactedIds = new Set<string>(),
		onDepthChange
	}: {
		rootId: string;
		rootName: string;
		nodes: SubgraphNodeDto[];
		edges: EdgeDto[];
		depth?: number;
		truncated?: boolean;
		impactedIds?: ReadonlySet<string>;
		onDepthChange?: (nextDepth: number) => void;
	} = $props();

	const nodeTypes: NodeTypes = { entity: EntityNodeCard };
	const edgeTypes: EdgeTypes = { relation: TopologyEdge };

	let layout = $state.raw<PartitionedLayout<EntityFlowNodeInput, EntityFlowEdgeInput> | null>(null);
	let computing = $state(true);
	let layoutError = $state<string | null>(null);
	let engine: Promise<ELK> | null = null;

	let selectedNodeId = $state<string | null>(null);
	let selectedEdgeId = $state<string | null>(null);
	let hoveredNodeId = $state<string | null>(null);
	let hoveredEdge = $state<{ edge: EdgeDto; x: number; y: number } | null>(null);
	let containerEl = $state<HTMLDivElement | null>(null);

	const inputs = $derived(buildEntityFlowInputs(rootId, nodes, edges, impactedIds));

	$effect(() => {
		const { columns: cols, nodes: flowNodes, edges: flowEdges } = inputs;
		let stale = false;
		computing = true;
		(async () => {
			try {
				engine ??= import('elkjs/lib/elk.bundled.js').then((m) => new m.default());
				const elkGraph = buildPartitionedElkGraph(cols, flowNodes, flowEdges, {
					nodeWidth: 244,
					nodeHeight: 78,
					labelHeight: 24
				});
				const result = await (await engine).layout(elkGraph);
				if (stale) return;
				layout = readPartitionedLayout(result, cols, flowNodes, flowEdges, {
					nodeWidth: 244,
					nodeHeight: 78
				});
				layoutError = null;
			} catch (err) {
				if (!stale) layoutError = err instanceof Error ? err.message : String(err);
			} finally {
				if (!stale) computing = false;
			}
		})();
		return () => {
			stale = true;
		};
	});

	$effect(() => {
		if (selectedNodeId && !nodes.some((n) => n.id === selectedNodeId)) selectedNodeId = null;
		if (selectedEdgeId && !inputs.edges.some((e) => e.id === selectedEdgeId)) selectedEdgeId = null;
	});

	const flow = $derived(
		layout
			? toEntityFlowElements(layout, { selectedNodeId, selectedEdgeId, hoveredNodeId })
			: { nodes: [], edges: [] }
	);

	const selectedNode = $derived(selectedNodeId ? (nodes.find((n) => n.id === selectedNodeId) ?? null) : null);
	const selectedEdge = $derived(
		selectedEdgeId ? (inputs.edges.find((e) => e.id === selectedEdgeId)?.edge ?? null) : null
	);
	const nodeNameById = $derived(new Map(nodes.map((n) => [n.id, n.name])));

	function selectNode(id: string) {
		selectedEdgeId = null;
		selectedNodeId = selectedNodeId === id ? null : id;
	}

	function selectEdge(id: string) {
		selectedNodeId = null;
		selectedEdgeId = selectedEdgeId === id ? null : id;
	}

	function clearSelection() {
		selectedNodeId = null;
		selectedEdgeId = null;
	}

	setFlowEdgeEvents({
		hover(id, event) {
			const hit = id ? inputs.edges.find((e) => e.id === id)?.edge : null;
			if (!hit || !event || !containerEl) {
				hoveredEdge = null;
				return;
			}
			const rect = containerEl.getBoundingClientRect();
			hoveredEdge = { edge: hit, x: event.clientX - rect.left, y: event.clientY - rect.top };
		},
		select: selectEdge
	});
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div bind:this={containerEl} onpointerleave={() => (hoveredEdge = null)} data-testid="topology-flow">
	<FlowCanvas
		nodes={flow.nodes}
		edges={flow.edges}
		bands={layout?.bands ?? []}
		layoutWidth={layout?.width ?? 0}
		layoutHeight={layout?.height ?? 0}
		layoutKey={layout}
		{nodeTypes}
		{edgeTypes}
		loading={!layout}
		{computing}
		error={layoutError}
		{selectedNodeId}
		hasSelection={Boolean(selectedNode || selectedEdge)}
		ariaLabel="Topology neighborhood graph for {rootName}"
		class="min-h-[380px]"
		onNodeClick={selectNode}
		onEdgeClick={selectEdge}
		onPaneClick={clearSelection}
		onNodeHover={(id) => (hoveredNodeId = id)}
	>
		{#snippet legend()}
			<ul class="flex flex-wrap items-center gap-x-3 gap-y-1 text-muted-foreground" aria-label="Relation legend">
				{#each RELATION_LEGEND as item (item.kind)}
					<li class="flex items-center gap-1.5">
						<svg width="18" height="8" aria-hidden="true">
							<line
								x1="0"
								y1="4"
								x2="18"
								y2="4"
								style="stroke: {item.color}; stroke-width: 2.5px;{item.dasharray ? ` stroke-dasharray: ${item.dasharray};` : ''}"
							/>
						</svg>
						<span class="font-mono text-[11px]">{item.label}</span>
					</li>
				{/each}
			</ul>
		{/snippet}

		{#snippet toolbar()}
			{#if truncated}
				<Badge variant="warning" class="text-[10px]">Capped at 120 nodes</Badge>
			{/if}
			{#if onDepthChange}
				<SegmentedControl.Root
					size="sm"
					variant="outline"
					aria-label="Topology hop depth"
					value={String(depth)}
					onValueChange={(v) => {
						const parsed = Number(v);
						if (parsed >= 1 && parsed <= 3 && parsed !== depth) onDepthChange(parsed);
					}}
				>
					<SegmentedControl.Item value="1">1 hop</SegmentedControl.Item>
					<SegmentedControl.Item value="2">2 hops</SegmentedControl.Item>
					<SegmentedControl.Item value="3">3 hops</SegmentedControl.Item>
				</SegmentedControl.Root>
			{/if}
		{/snippet}

		{#snippet tooltip()}
			{#if hoveredEdge}
				{@const e = hoveredEdge.edge}
				<div
					class="pointer-events-none absolute z-50 w-max max-w-72 rounded-md border border-border bg-popover px-2.5 py-2 text-xs text-popover-foreground shadow-md"
					style="left: {Math.min(hoveredEdge.x + 14, Math.max(12, (containerEl?.clientWidth ?? 400) - 290))}px; top: {hoveredEdge.y + 14}px;"
					role="tooltip"
				>
					<div class="font-mono font-semibold">{e.kind}</div>
					<div class="text-muted-foreground break-words">
						{nodeNameById.get(e.from_id) ?? e.from_id} → {nodeNameById.get(e.to_id) ?? e.to_id}
					</div>
					<div class="mt-1 text-[11px] text-muted-foreground">Source: <span class="font-mono">{e.source}</span></div>
					{#if Object.keys(e.attrs).length > 0}
						<div class="mt-1.5 flex flex-wrap gap-1">
							{#each Object.entries(e.attrs) as [k, v] (k)}
								<span class="rounded bg-muted px-1 font-mono text-[10px]">{k}={v}</span>
							{/each}
						</div>
					{/if}
				</div>
			{/if}
		{/snippet}

		{#snippet detail()}
			{#if selectedNode}
				<div class="space-y-3" data-testid="topology-node-detail">
					<div class="space-y-1">
						<div class="flex flex-wrap items-center gap-1.5">
							<h3 class="text-sm font-semibold break-words">{selectedNode.name}</h3>
							<Badge variant={selectedNode.state === 'present' ? 'secondary' : 'destructive'}>
								{selectedNode.state}
							</Badge>
							{#if impactedIds.has(selectedNode.id)}
								<Badge variant="warning">Blast radius</Badge>
							{/if}
						</div>
						<p class="font-mono text-xs break-all text-muted-foreground">{selectedNode.id}</p>
					</div>
					<dl class="grid grid-cols-1 gap-2 text-xs">
						<div class="rounded border border-border p-2">
							<dt class="text-muted-foreground">Class</dt>
							<dd class="mt-0.5 font-medium">{selectedNode.class}</dd>
						</div>
						<div class="rounded border border-border p-2">
							<dt class="text-muted-foreground">Owner Group</dt>
							<dd class="mt-0.5 font-mono">{selectedNode.owner_group ?? '—'}</dd>
						</div>
						<div class="rounded border border-border p-2">
							<dt class="text-muted-foreground">Org Path</dt>
							<dd class="mt-0.5 font-mono">{formatOrgPath(selectedNode.org_path)}</dd>
						</div>
					</dl>
					<div class="flex flex-wrap gap-2">
						{#if selectedNode.id !== rootId}
							<Button size="sm" variant="outline" href={resolve('/entities/[id]', { id: selectedNode.id })}>
								Open entity
							</Button>
						{/if}
						<Button size="sm" variant="ghost" onclick={clearSelection}>Close</Button>
					</div>
				</div>
			{:else if selectedEdge}
				<div class="space-y-3" data-testid="topology-edge-detail">
					<div class="space-y-1">
						<h3 class="font-mono text-sm font-semibold">{selectedEdge.kind}</h3>
						<p class="text-xs break-words text-muted-foreground">
							{nodeNameById.get(selectedEdge.from_id) ?? selectedEdge.from_id} → {nodeNameById.get(selectedEdge.to_id) ?? selectedEdge.to_id}
						</p>
					</div>
					<dl class="grid grid-cols-1 gap-2 text-xs">
						<div class="rounded border border-border p-2">
							<dt class="text-muted-foreground">Source</dt>
							<dd class="mt-0.5 font-mono">{selectedEdge.source}</dd>
						</div>
						{#if Object.keys(selectedEdge.attrs).length > 0}
							<div class="rounded border border-border p-2">
								<dt class="text-muted-foreground">Attributes</dt>
								<dd class="mt-1 flex flex-wrap gap-1">
									{#each Object.entries(selectedEdge.attrs) as [k, v] (k)}
										<Badge variant="secondary" class="font-mono text-[10px]">{k}={v}</Badge>
									{/each}
								</dd>
							</div>
						{/if}
					</dl>
					<div class="flex flex-wrap gap-2">
						<Button size="sm" variant="outline" onclick={() => selectNode(selectedEdge.from_id)}>Select source</Button>
						<Button size="sm" variant="outline" onclick={() => selectNode(selectedEdge.to_id)}>Select target</Button>
						<Button size="sm" variant="ghost" onclick={clearSelection}>Close</Button>
					</div>
				</div>
			{/if}
		{/snippet}
	</FlowCanvas>
</div>
