<script lang="ts">
	import { onMount } from 'svelte';
	import { resolve } from '$app/paths';
	import { Badge } from '@convexio/ui/badge';
	import { Button } from '@convexio/ui/button';
	import { DataTable, type TableColumn } from '@convexio/ui/data-table';
	import { api, type Schemas } from '#lib/api/client';
	import SnapshotTrendChart from '#lib/components/SnapshotTrendChart.svelte';
	import { formatCount, formatTimestamp } from '#lib/format';

	let snapshots = $state<Schemas['SnapshotSummaryDto'][]>([]);
	let fromNum = $state<number | null>(null);
	let toNum = $state<number | null>(null);
	let diff = $state<Schemas['SnapshotDiffDto'] | null>(null);
	let loading = $state(true);
	let diffLoading = $state(false);
	let errorMsg = $state<string | null>(null);

	function countFromJson(obj: unknown, key: string): number {
		if (!obj || typeof obj !== 'object') return 0;
		const val = (obj as Record<string, unknown>)[key];
		return typeof val === 'number' ? val : 0;
	}

	const columns: TableColumn<Schemas['SnapshotSummaryDto']>[] = [
		{ id: 'number', header: 'Snapshot', rowHeader: true, class: 'font-mono text-xs' },
		{ id: 'state', header: 'State' },
		{ id: 'entities', header: 'Entities', align: 'end' },
		{ id: 'drifts', header: 'Drifts', align: 'end' },
		{ id: 'activated_at', header: 'Activated', class: 'font-mono text-xs' }
	];

	const diffColumns: TableColumn<Schemas['EntityDiffEntryDto']>[] = [
		{ id: 'entity_id', header: 'Entity ID', rowHeader: true, class: 'font-mono text-xs' },
		{ id: 'name', header: 'Name' },
		{ id: 'class', header: 'Class' },
		{ id: 'changed_fields', header: 'Changed Fields', class: 'font-mono text-xs' }
	];

	async function runDiff(event?: SubmitEvent) {
		event?.preventDefault();
		if (fromNum === null || toNum === null) return;
		diffLoading = true;
		errorMsg = null;
		try {
			const res = await api.GET('/api/v1/snapshots/diff', {
				params: { query: { from: fromNum, to: toNum } }
			});
			if (res.error) errorMsg = res.error.detail || 'Failed to compute snapshot diff';
			else diff = res.data ?? null;
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			diffLoading = false;
		}
	}

	onMount(async () => {
		try {
			const res = await api.GET('/api/v1/snapshots', { params: { query: { limit: 50 } } });
			if (res.error) errorMsg = res.error.detail || 'Failed to load snapshots';
			else if (res.data) {
				snapshots = res.data;
				if (snapshots.length >= 2) {
					toNum = snapshots[0].number;
					fromNum = snapshots[1].number;
					await runDiff();
				}
			}
		} catch (err) {
			errorMsg = err instanceof Error ? err.message : 'Unable to reach Cadastrum API';
		} finally {
			loading = false;
		}
	});
</script>

<div class="space-y-6">
	<div class="flex flex-wrap items-baseline justify-between gap-2">
		<h1 class="text-xl font-semibold tracking-tight">Snapshots & Diff</h1>
		<span class="text-xs text-muted-foreground tabular-nums">{formatCount(snapshots.length)} recorded</span>
	</div>

	{#if snapshots.length >= 2}
		<form
			onsubmit={runDiff}
			data-table-toolbar
			aria-label="Compare snapshots"
			class="flex flex-wrap items-center gap-3 rounded border border-border bg-card p-3"
		>
			<label class="flex items-center gap-1.5 text-xs text-muted-foreground">
				<span>From</span>
				<select
					bind:value={fromNum}
					aria-label="Base snapshot"
					class="h-8 rounded border border-input bg-background px-2 text-xs text-foreground"
				>
					{#each snapshots as s (s.id)}
						<option value={s.number}>#{s.number} ({s.state})</option>
					{/each}
				</select>
			</label>
			<label class="flex items-center gap-1.5 text-xs text-muted-foreground">
				<span>To</span>
				<select
					bind:value={toNum}
					aria-label="Target snapshot"
					class="h-8 rounded border border-input bg-background px-2 text-xs text-foreground"
				>
					{#each snapshots as s (s.id)}
						<option value={s.number}>#{s.number} ({s.state})</option>
					{/each}
				</select>
			</label>
			<Button type="submit" size="sm" class="h-8" disabled={diffLoading}>
				{diffLoading ? 'Comparing…' : 'Compare'}
			</Button>
		</form>
	{/if}

	{#if errorMsg}
		<div class="border border-destructive/40 bg-destructive/10 text-destructive rounded p-4 text-sm">{errorMsg}</div>
	{/if}

	{#if diff}
		<section class="space-y-4">
			<div class="grid grid-cols-2 md:grid-cols-5 gap-3">
				<div class="rounded border border-border bg-card p-3">
					<div class="text-xs text-muted-foreground">Added</div>
					<div class="mt-1 text-xl font-semibold tabular-nums">{formatCount(diff.added.length)}</div>
				</div>
				<div class="rounded border border-border bg-card p-3">
					<div class="text-xs text-muted-foreground">Updated</div>
					<div class="mt-1 text-xl font-semibold tabular-nums">{formatCount(diff.updated.length)}</div>
				</div>
				<div class="rounded border border-border bg-card p-3">
					<div class="text-xs text-muted-foreground">Removed</div>
					<div class="mt-1 text-xl font-semibold tabular-nums">{formatCount(diff.removed.length)}</div>
				</div>
				<div class="rounded border border-border bg-card p-3">
					<div class="text-xs text-muted-foreground">Drift Delta</div>
					<div class="mt-1 text-xl font-semibold tabular-nums">{diff.drift_delta >= 0 ? `+${formatCount(diff.drift_delta)}` : formatCount(diff.drift_delta)}</div>
				</div>
				<div class="rounded border border-border bg-card p-3">
					<div class="text-xs text-muted-foreground">Quality Delta</div>
					<div class="mt-1 text-xl font-semibold tabular-nums">{diff.quality_delta >= 0 ? `+${formatCount(diff.quality_delta)}` : formatCount(diff.quality_delta)}</div>
				</div>
			</div>

			{#if diff.added.length > 0}
				<div class="space-y-2">
					<h2 class="text-sm font-semibold">Added Entities ({formatCount(diff.added.length)})</h2>
					<!-- eslint-disable-next-line ops-svelte/list-needs-toolbar-or-pagination -- bounded diff section -->
					<DataTable rows={diff.added} columns={diffColumns} getRowId={(r) => r.entity_id} label="Added entities" testid="diff-added-table">
						{#snippet cell(row, col, text)}
							{#if col.id === 'entity_id'}
								<a href={resolve('/entities/[id]', { id: row.entity_id })} class="underline underline-offset-2 hover:text-primary">{row.entity_id}</a>
							{:else if col.id === 'changed_fields'}
								—
							{:else}
								{text}
							{/if}
						{/snippet}
					</DataTable>
				</div>
			{/if}

			{#if diff.updated.length > 0}
				<div class="space-y-2">
					<h2 class="text-sm font-semibold">Updated Entities ({formatCount(diff.updated.length)})</h2>
					<!-- eslint-disable-next-line ops-svelte/list-needs-toolbar-or-pagination -- bounded diff section -->
					<DataTable rows={diff.updated} columns={diffColumns} getRowId={(r) => r.entity_id} label="Updated entities" testid="diff-updated-table">
						{#snippet cell(row, col, text)}
							{#if col.id === 'entity_id'}
								<a href={resolve('/entities/[id]', { id: row.entity_id })} class="underline underline-offset-2 hover:text-primary">{row.entity_id}</a>
							{:else if col.id === 'changed_fields'}
								{row.changed_fields.join(', ')}
							{:else}
								{text}
							{/if}
						{/snippet}
					</DataTable>
				</div>
			{/if}

			{#if diff.removed.length > 0}
				<div class="space-y-2">
					<h2 class="text-sm font-semibold">Removed Entities ({formatCount(diff.removed.length)})</h2>
					<!-- eslint-disable-next-line ops-svelte/list-needs-toolbar-or-pagination -- bounded diff section -->
					<DataTable rows={diff.removed} columns={diffColumns} getRowId={(r) => r.entity_id} label="Removed entities" testid="diff-removed-table">
						{#snippet cell(_row, col, text)}
							{#if col.id === 'changed_fields'}
								—
							{:else}
								{text}
							{/if}
						{/snippet}
					</DataTable>
				</div>
			{/if}
		</section>
	{/if}

	<SnapshotTrendChart {snapshots} />

	<section class="space-y-2">
		<h2 class="text-sm font-semibold">Snapshot History</h2>
		{#if loading}
			<p class="text-sm text-muted-foreground">Loading snapshots…</p>
		{:else if snapshots.length === 0}
			<p class="text-sm text-muted-foreground">No snapshots activated yet.</p>
		{:else}
			<!-- eslint-disable-next-line ops-svelte/list-needs-toolbar-or-pagination -- bounded history of last 50 snapshots -->
			<DataTable rows={snapshots} {columns} getRowId={(s) => s.id} label="Snapshot history" testid="snapshots-table">
				{#snippet cell(row, col, text)}
					{#if col.id === 'number'}
						#{formatCount(row.number)}
					{:else if col.id === 'state'}
						<Badge variant={row.state === 'active' ? 'secondary' : 'outline'}>{row.state}</Badge>
					{:else if col.id === 'entities'}
						<span class="tabular-nums">{formatCount(countFromJson(row.counts, 'entities'))}</span>
					{:else if col.id === 'drifts'}
						<span class="tabular-nums">{formatCount(countFromJson(row.counts, 'drifts'))}</span>
					{:else if col.id === 'activated_at'}
						{formatTimestamp(row.activated_at)}
					{:else}
						{text}
					{/if}
				{/snippet}
			</DataTable>
		{/if}
	</section>
</div>
