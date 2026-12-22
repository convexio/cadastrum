import type { Edge, Node } from '@xyflow/svelte';
import {
	sourcePortId,
	targetPortId,
	traceFlowGraph,
	type FlowColumn,
	type FlowEdgeInput,
	type FlowEdgeLabelBox,
	type FlowNodeInput,
	type FlowPoint,
	type FlowPortPos,
	type PartitionedLayout
} from '@convexio/ui/flow/layout';
import type { Schemas } from '#lib/api/client';

export type SubgraphNodeDto = Schemas['SubgraphNodeDto'];
export type EdgeDto = Schemas['EdgeDto'];

export interface EntityFlowNodeInput extends FlowNodeInput {
	entity: SubgraphNodeDto;
	isRoot: boolean;
	isImpacted: boolean;
}

export interface EntityFlowEdgeInput extends FlowEdgeInput {
	edge: EdgeDto;
}

export interface EntityCardData extends Record<string, unknown> {
	entity: SubgraphNodeDto;
	isRoot: boolean;
	isImpacted: boolean;
	ports: FlowPortPos[];
	width: number;
	height: number;
	selected: boolean;
	dimmed: boolean;
	hovered: boolean;
}

export type EntityCardNode = Node<EntityCardData, 'entity'>;

export interface TopologyEdgeData extends Record<string, unknown> {
	edge: EdgeDto;
	points: FlowPoint[];
	label: FlowEdgeLabelBox | null;
	color: string;
	width: number;
	dasharray?: string;
	highlighted: boolean;
	dimmed: boolean;
	selected: boolean;
}

export type TopologyFlowEdge = Edge<TopologyEdgeData, 'relation'>;

export const RELATION_LEGEND: { kind: string; label: string; color: string; dasharray?: string }[] = [
	{ kind: 'runs_on', label: 'runs_on', color: 'var(--primary)' },
	{ kind: 'depends_on', label: 'depends_on', color: 'var(--info)' },
	{ kind: 'routes_to', label: 'routes_to', color: 'var(--success)' },
	{ kind: 'belongs_to', label: 'belongs_to', color: 'var(--muted-foreground)', dasharray: '5 3' },
	{ kind: 'owned_by', label: 'owned_by', color: 'var(--warning)', dasharray: '3 3' }
];

export function relationStyle(kind: string): { color: string; dasharray?: string } {
	const found = RELATION_LEGEND.find((r) => r.kind === kind);
	return found ? { color: found.color, dasharray: found.dasharray } : { color: 'var(--muted-foreground)' };
}

export function hopColumnId(hop: number): string {
	return `hop:${hop}`;
}

export function hopColumnTitle(hop: number): string {
	if (hop === 0) return 'Selected Entity';
	if (hop === -1) return 'Dependents (-1)';
	if (hop < -1) return `Dependents (${hop})`;
	if (hop === 1) return 'Dependencies (+1)';
	return `Dependencies (+${hop})`;
}

export function buildEntityFlowInputs(
	rootId: string,
	nodes: readonly SubgraphNodeDto[],
	edges: readonly EdgeDto[],
	impactedIds: ReadonlySet<string>
): { columns: FlowColumn[]; nodes: EntityFlowNodeInput[]; edges: EntityFlowEdgeInput[] } {
	const hops = [...new Set(nodes.map((n) => n.hop))].sort((a, b) => a - b);
	const columns: FlowColumn[] = hops.map((hop, idx) => ({
		id: hopColumnId(hop),
		title: hopColumnTitle(hop),
		rank: idx
	}));

	const flowNodes: EntityFlowNodeInput[] = nodes.map((entity) => ({
		id: entity.id,
		column: hopColumnId(entity.hop),
		entity,
		isRoot: entity.id === rootId,
		isImpacted: impactedIds.has(entity.id)
	}));

	const flowEdges: EntityFlowEdgeInput[] = edges.map((edge, idx) => ({
		id: `${edge.from_id}|${edge.kind}|${edge.to_id}|${idx}`,
		from: edge.from_id,
		to: edge.to_id,
		label: edge.kind,
		edge
	}));

	return { columns, nodes: flowNodes, edges: flowEdges };
}

export function toEntityFlowElements(
	layout: PartitionedLayout<EntityFlowNodeInput, EntityFlowEdgeInput>,
	focus: { selectedNodeId: string | null; selectedEdgeId: string | null; hoveredNodeId: string | null }
): { nodes: EntityCardNode[]; edges: TopologyFlowEdge[] } {
	const routeEdges = layout.routes.map((r) => r.edge);
	let lit: { nodes: Set<string>; edges: Set<string> } | null = null;
	if (focus.selectedNodeId && layout.cards.some((c) => c.id === focus.selectedNodeId)) {
		lit = traceFlowGraph(routeEdges, focus.selectedNodeId);
	} else if (focus.selectedEdgeId) {
		const hit = routeEdges.find((e) => e.id === focus.selectedEdgeId);
		if (hit) lit = { nodes: new Set([hit.from, hit.to]), edges: new Set([hit.id]) };
	}

	const hoveredEdges = new Set(
		focus.hoveredNodeId
			? routeEdges.filter((e) => e.from === focus.hoveredNodeId || e.to === focus.hoveredNodeId).map((e) => e.id)
			: []
	);

	return {
		nodes: layout.cards.map((c) => ({
			id: c.id,
			type: 'entity',
			position: { x: c.x, y: c.y },
			width: c.width,
			height: c.height,
			selected: c.id === focus.selectedNodeId,
			draggable: false,
			connectable: false,
			ariaLabel: `${c.node.entity.name} (${c.node.entity.class})`,
			data: {
				entity: c.node.entity,
				isRoot: c.node.isRoot,
				isImpacted: c.node.isImpacted,
				ports: c.ports,
				width: c.width,
				height: c.height,
				selected: c.id === focus.selectedNodeId,
				dimmed: lit !== null && !lit.nodes.has(c.id),
				hovered: c.id === focus.hoveredNodeId
			}
		})),
		edges: layout.routes.map((r) => {
			const highlighted = (lit?.edges.has(r.id) ?? false) || hoveredEdges.has(r.id);
			const rel = relationStyle(r.edge.edge.kind);
			return {
				id: r.id,
				type: 'relation',
				source: r.edge.from,
				target: r.edge.to,
				sourceHandle: sourcePortId(r.id),
				targetHandle: targetPortId(r.id),
				selected: r.id === focus.selectedEdgeId,
				zIndex: highlighted ? 10 : 0,
				ariaLabel: `${r.edge.from} ${r.edge.edge.kind} ${r.edge.to}`,
				data: {
					edge: r.edge.edge,
					points: r.points,
					label: r.label,
					color: rel.color,
					width: highlighted ? 3 : 1.75,
					dasharray: rel.dasharray,
					highlighted,
					dimmed: lit !== null && !lit.edges.has(r.id),
					selected: r.id === focus.selectedEdgeId
				}
			};
		})
	};
}
