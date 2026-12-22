<script lang="ts">
	import type { NodeProps } from '@xyflow/svelte';
	import { Badge } from '@convexio/ui/badge';
	import { FlowCard, type FlowCardTone } from '@convexio/ui/flow';
	import type { EntityCardNode } from './types';

	let { data }: NodeProps<EntityCardNode> = $props();

	const entity = $derived(data.entity);
	const tone = $derived<FlowCardTone>(
		entity.state !== 'present'
			? 'destructive'
			: data.isImpacted
				? 'warning'
				: data.isRoot
					? 'primary'
					: 'default'
	);
	const subtitle = $derived(entity.owner_group ? `${entity.class} · ${entity.owner_group}` : entity.class);
	const tooltipTitle = $derived([entity.name, entity.id, subtitle].filter(Boolean).join('\n'));
</script>

<FlowCard
	ports={data.ports}
	width={data.width}
	height={data.height}
	selected={data.selected}
	hovered={data.hovered}
	dimmed={data.dimmed}
	{tone}
	title={tooltipTitle}
>
	<div class="flex min-w-0 items-center gap-1.5">
		<span class="min-w-0 flex-1 truncate text-[13px] leading-4 font-semibold" title={entity.name}>
			{entity.name}
		</span>
		{#if data.isImpacted}
			<Badge variant="warning" class="h-4.5 shrink-0 px-1.5 text-[10px] font-semibold">Impacted</Badge>
		{:else if data.isRoot}
			<Badge variant="secondary" class="h-4.5 shrink-0 px-1.5 text-[10px] font-semibold">Focus</Badge>
		{:else}
			<Badge variant="outline" class="h-4.5 shrink-0 px-1.5 text-[10px]">{entity.class}</Badge>
		{/if}
	</div>
	<div class="truncate font-mono text-[11px] leading-4 text-muted-foreground" title={entity.id}>
		{entity.id}
	</div>
	<div class="truncate text-[11px] leading-4 text-muted-foreground" title={subtitle}>
		{subtitle}
	</div>
</FlowCard>
