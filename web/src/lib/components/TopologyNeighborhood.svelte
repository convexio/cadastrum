<script lang="ts">
	import type { Schemas } from '#lib/api/client';

	let {
		centerId,
		centerName,
		inbound,
		outbound
	}: {
		centerId: string;
		centerName: string;
		inbound: Schemas['EdgeDto'][];
		outbound: Schemas['EdgeDto'][];
	} = $props();

	const width = 760;
	const rowGap = 54;
	const height = $derived(Math.max(180, Math.max(inbound.length, outbound.length, 1) * rowGap + 60));
	const midY = $derived(height / 2);

	function nodeY(index: number, count: number): number {
		if (count <= 1) return midY;
		const span = (count - 1) * rowGap;
		return midY - span / 2 + index * rowGap;
	}
</script>

<div class="rounded border border-border bg-card p-3 overflow-x-auto">
	<svg
		viewBox="0 0 {width} {height}"
		class="w-full min-w-[540px] h-auto"
		role="img"
		aria-label="Topology neighborhood graph for {centerName}"
	>
		{#each inbound as edge, idx (`in:${edge.from_id}:${edge.kind}:${idx}`)}
			{@const y = nodeY(idx, inbound.length)}
			<line x1="210" y1={y} x2="290" y2={midY} stroke="var(--color-border)" stroke-width="1.5" />
			<text x="250" y={(y + midY) / 2 - 4} text-anchor="middle" fill="var(--color-muted-foreground)" font-size="10">
				{edge.kind}
			</text>
			<rect x="16" y={y - 16} width="194" height="32" rx="4" fill="var(--color-muted)" stroke="var(--color-border)" />
			<text x="113" y={y + 4} text-anchor="middle" fill="var(--color-foreground)" font-size="11">
				{edge.from_id.length > 26 ? `${edge.from_id.slice(0, 25)}…` : edge.from_id}
			</text>
		{/each}

		{#each outbound as edge, idx (`out:${edge.to_id}:${edge.kind}:${idx}`)}
			{@const y = nodeY(idx, outbound.length)}
			<line x1="470" y1={midY} x2="550" y2={y} stroke="var(--color-border)" stroke-width="1.5" />
			<text x="510" y={(y + midY) / 2 - 4} text-anchor="middle" fill="var(--color-muted-foreground)" font-size="10">
				{edge.kind}
			</text>
			<rect x="550" y={y - 16} width="194" height="32" rx="4" fill="var(--color-muted)" stroke="var(--color-border)" />
			<text x="647" y={y + 4} text-anchor="middle" fill="var(--color-foreground)" font-size="11">
				{edge.to_id.length > 26 ? `${edge.to_id.slice(0, 25)}…` : edge.to_id}
			</text>
		{/each}

		<rect x="290" y={midY - 22} width="180" height="44" rx="4" fill="var(--color-primary)" />
		<text x="380" y={midY - 2} text-anchor="middle" fill="var(--color-primary-foreground)" font-size="12" font-weight="600">
			{centerName.length > 22 ? `${centerName.slice(0, 21)}…` : centerName}
		</text>
		<text x="380" y={midY + 13} text-anchor="middle" fill="var(--color-primary-foreground)" font-size="9">
			{centerId.length > 26 ? `${centerId.slice(0, 25)}…` : centerId}
		</text>
	</svg>
</div>
