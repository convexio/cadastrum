<script lang="ts">
	import { LineChart } from 'layerchart';
	import { ChartContainer, type ChartConfig } from '@convexio/ui/chart';
	import type { Schemas } from '#lib/api/client';

	let { snapshots }: { snapshots: Schemas['SnapshotSummaryDto'][] } = $props();

	function countFromJson(obj: unknown, key: string): number {
		if (!obj || typeof obj !== 'object') return 0;
		const val = (obj as Record<string, unknown>)[key];
		return typeof val === 'number' ? val : 0;
	}

	const chartConfig: ChartConfig = {
		entities: { label: 'Entities', color: 'var(--primary)' },
		drifts: { label: 'Config Drifts', color: 'var(--warning)' },
		quality: { label: 'Quality Issues', color: 'var(--destructive)' }
	};

	const points = $derived(
		[...snapshots]
			.sort((a, b) => a.number - b.number)
			.map((s) => ({
				snapshot: s.number,
				label: `#${s.number}`,
				entities: countFromJson(s.counts, 'entities'),
				drifts: countFromJson(s.counts, 'drifts'),
				quality: countFromJson(s.counts, 'quality_issues')
			}))
	);

	const maxY = $derived(
		Math.max(1, ...points.flatMap((p) => [p.entities, p.drifts, p.quality]))
	);
</script>

{#if points.length >= 2}
	<section class="rounded-lg border border-border bg-card p-4 space-y-3" aria-label="Snapshot count trends">
		<div class="flex flex-wrap items-center justify-between gap-2">
			<h2 class="text-sm font-semibold">Snapshot Trends</h2>
			<ul class="flex flex-wrap items-center gap-4 text-xs text-muted-foreground" aria-label="Trend series legend">
				<li class="flex items-center gap-1.5">
					<span class="inline-block size-2.5 rounded-xs" style="background: var(--primary);" aria-hidden="true"></span>
					Entities
				</li>
				<li class="flex items-center gap-1.5">
					<span class="inline-block size-2.5 rounded-xs" style="background: var(--warning);" aria-hidden="true"></span>
					Config Drifts
				</li>
				<li class="flex items-center gap-1.5">
					<span class="inline-block size-2.5 rounded-xs" style="background: var(--destructive);" aria-hidden="true"></span>
					Quality Issues
				</li>
			</ul>
		</div>

		<ChartContainer config={chartConfig} class="aspect-auto h-48 w-full">
			<LineChart
				data={points}
				x="snapshot"
				yDomain={[0, Math.ceil(maxY * 1.2)]}
				padding={{ left: 36, right: 16, bottom: 24, top: 8 }}
				series={[
					{ key: 'entities', label: 'Entities', color: 'var(--primary)' },
					{ key: 'drifts', label: 'Config Drifts', color: 'var(--warning)' },
					{ key: 'quality', label: 'Quality Issues', color: 'var(--destructive)' }
				]}
				props={{
					spline: { strokeWidth: 2 },
					xAxis: { format: (v: number) => `#${v}` }
				}}
			/>
		</ChartContainer>
	</section>
{/if}
