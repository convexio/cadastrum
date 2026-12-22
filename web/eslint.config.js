import { createSvelteConfig } from '@ops/eslint-plugin-svelte';

export default createSvelteConfig({
	tier2: 'error',
	ignores: ['build/**', '.svelte-kit/**', 'src/lib/api/schema.d.ts', 'test-results/**', 'playwright-report/**']
});
