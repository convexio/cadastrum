<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import { Button } from '@convexio/ui/button';
	import { Input } from '@convexio/ui/input';
	import Key from 'phosphor-svelte/lib/Key';
	import Moon from 'phosphor-svelte/lib/Moon';
	import Sun from 'phosphor-svelte/lib/Sun';
	import { uiState } from '#lib/theme.svelte';

	let { children } = $props();
	let tokenOpen = $state(false);
	let tokenDraft = $state('');

	const navItems = [
		{ href: '/' as const, label: 'Overview' },
		{ href: '/entities' as const, label: 'Entities' },
		{ href: '/services' as const, label: 'Services' },
		{ href: '/drift' as const, label: 'Drift' },
		{ href: '/quality' as const, label: 'Quality' },
		{ href: '/snapshots' as const, label: 'Snapshots' },
		{ href: '/changes' as const, label: 'Changes' }
	];

	onMount(() => {
		uiState.init();
		tokenDraft = uiState.token;
	});

	function isActive(href: string): boolean {
		const pathname = page.url.pathname;
		if (href === '/') return pathname === '/';
		return pathname === href || pathname.startsWith(`${href}/`);
	}

	function saveToken(event: SubmitEvent) {
		event.preventDefault();
		uiState.saveToken(tokenDraft);
		tokenOpen = false;
		if (typeof location !== 'undefined') {
			location.reload();
		}
	}
</script>

<div class="min-h-screen bg-background text-foreground flex flex-col">
	<header class="border-b border-border bg-card">
		<div class="mx-auto max-w-7xl px-4 sm:px-6 h-14 flex items-center justify-between gap-4">
			<div class="flex items-center gap-6 min-w-0">
				<a href={resolve('/')} class="font-semibold tracking-tight text-foreground shrink-0">
					Cadastrum
				</a>
				<nav aria-label="Primary navigation" class="flex items-center gap-1 overflow-x-auto">
					{#each navItems as item (item.href)}
						<a
							href={resolve(item.href)}
							aria-current={isActive(item.href) ? 'page' : undefined}
							class="px-2.5 py-1.5 rounded text-sm transition-colors whitespace-nowrap {isActive(item.href)
								? 'bg-primary text-primary-foreground font-medium'
								: 'text-muted-foreground hover:text-foreground hover:bg-accent'}"
						>
							{item.label}
						</a>
					{/each}
				</nav>
			</div>

			<div class="flex items-center gap-2 shrink-0">
				<Button
					variant="outline"
					size="sm"
					class="h-8 gap-1.5"
					aria-expanded={tokenOpen}
					aria-label="Configure reader API token"
					data-agent-hidden
					onclick={() => {
						tokenDraft = uiState.token;
						tokenOpen = !tokenOpen;
					}}
				>
					<Key class="size-4" aria-hidden="true" />
					<span class="max-sm:sr-only">{uiState.token ? 'Token set' : 'Auth token'}</span>
				</Button>
				<Button
					variant="outline"
					size="sm"
					class="size-8 p-0"
					aria-label={uiState.dark ? 'Switch to light theme' : 'Switch to dark theme'}
					data-agent-hidden
					onclick={() => uiState.toggleTheme()}
				>
					{#if uiState.dark}
						<Sun class="size-4" aria-hidden="true" />
					{:else}
						<Moon class="size-4" aria-hidden="true" />
					{/if}
				</Button>
			</div>
		</div>

		{#if tokenOpen}
			<div class="border-t border-border bg-muted/40">
				<form onsubmit={saveToken} class="mx-auto max-w-7xl px-4 sm:px-6 py-3 flex flex-wrap items-center gap-2">
					<label for="reader-token-input" class="text-xs font-medium text-muted-foreground">
						Read-only Bearer token (sessionStorage):
					</label>
					<Input
						id="reader-token-input"
						type="password"
						bind:value={tokenDraft}
						placeholder="Paste reader token or leave blank"
						class="max-w-sm h-8 text-xs font-mono"
						data-agent-secret
					/>
					<Button type="submit" size="sm" class="h-8">Apply</Button>
					<Button
						type="button"
						variant="outline"
						size="sm"
						class="h-8"
						onclick={() => {
							tokenDraft = '';
							uiState.saveToken('');
							tokenOpen = false;
						}}
					>
						Clear
					</Button>
				</form>
			</div>
		{/if}
	</header>

	<main class="mx-auto w-full max-w-7xl px-4 sm:px-6 py-6 flex-1">
		{@render children()}
	</main>
</div>
