import createClient from 'openapi-fetch';
import type { components, paths } from './schema';

export type Schemas = components['schemas'];

const TOKEN_STORAGE_KEY = 'cadastrum-reader-token';

export function getStoredToken(): string {
	if (typeof sessionStorage === 'undefined') return '';
	try {
		return sessionStorage.getItem(TOKEN_STORAGE_KEY) ?? '';
	} catch {
		return '';
	}
}

export function setStoredToken(token: string): void {
	if (typeof sessionStorage === 'undefined') return;
	try {
		const trimmed = token.trim();
		if (trimmed) {
			sessionStorage.setItem(TOKEN_STORAGE_KEY, trimmed);
		} else {
			sessionStorage.removeItem(TOKEN_STORAGE_KEY);
		}
	} catch {
		// Ignore storage restrictions in private contexts.
	}
}

export function createApiClient() {
	return createClient<paths>({
		baseUrl: '',
		fetch: (input: Request) => {
			const token = getStoredToken();
			if (token) {
				const headers = new Headers(input.headers);
				headers.set('Authorization', `Bearer ${token}`);
				return globalThis.fetch(new Request(input, { headers }));
			}
			return globalThis.fetch(input);
		}
	});
}

export const api = createApiClient();
