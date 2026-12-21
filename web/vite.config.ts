/// <reference types="vitest/config" />
import { sveltekit } from '@sveltejs/kit/vite';
import adapter from '@sveltejs/adapter-static';
import tailwindcss from '@tailwindcss/vite';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

const webRoot = fileURLToPath(new URL('.', import.meta.url));

function buildVersion(): string {
	const inputs = [
		join(webRoot, 'src'),
		join(webRoot, '../branding'),
		join(webRoot, 'package.json'),
		join(webRoot, 'vite.config.ts')
	];
	const hash = createHash('sha256');
	const walk = (entry: string): void => {
		if (!fs.existsSync(entry)) return;
		const st = fs.statSync(entry);
		if (st.isDirectory()) {
			for (const name of fs.readdirSync(entry).sort()) {
				walk(join(entry, name));
			}
			return;
		}
		if (st.isFile()) {
			hash.update(relative(webRoot, entry).replaceAll('\\', '/'));
			hash.update('\0');
			hash.update(fs.readFileSync(entry));
			hash.update('\0');
		}
	};
	for (const input of inputs) walk(input);
	return hash.digest('hex').slice(0, 16);
}

export default defineConfig({
	build: {
		sourcemap: false
	},
	plugins: [
		tailwindcss(),
		sveltekit({
			adapter: adapter({
				pages: 'build',
				assets: 'build',
				fallback: 'index.html',
				strict: true
			}),
			version: { name: buildVersion() }
		})
	],
	server: {
		proxy: {
			'/api': 'http://127.0.0.1:8080',
			'/healthz': 'http://127.0.0.1:8080',
			'/readyz': 'http://127.0.0.1:8080',
			'/metrics': 'http://127.0.0.1:8080'
		}
	},
	test: {
		pool: 'threads',
		include: ['src/**/*.test.ts'],
		environment: 'node'
	}
});
