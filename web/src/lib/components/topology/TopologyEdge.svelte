<script lang="ts">
	import type { EdgeProps } from '@xyflow/svelte';
	import { FlowEdge } from '@convexio/ui/flow';
	import type { TopologyFlowEdge } from './types';

	let { id, data }: EdgeProps<TopologyFlowEdge> = $props();
	const d = $derived(data!);
</script>

<FlowEdge
	{id}
	points={d.points}
	label={d.label}
	labelText={d.edge.kind}
	color={d.color}
	width={d.width}
	dasharray={d.dasharray}
	highlighted={d.highlighted}
	dimmed={d.dimmed}
	selected={d.selected}
/>
