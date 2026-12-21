import { getStoredToken, setStoredToken } from './api/client';

class UiState {
	dark = $state(false);
	token = $state('');

	init() {
		if (typeof document === 'undefined') return;
		this.dark = document.documentElement.classList.contains('dark');
		this.token = getStoredToken();
	}

	toggleTheme() {
		this.dark = !this.dark;
		if (typeof document !== 'undefined') {
			document.documentElement.classList.toggle('dark', this.dark);
		}
		if (typeof localStorage !== 'undefined') {
			try {
				localStorage.setItem('cadastrum-theme', this.dark ? 'dark' : 'light');
			} catch {
				// Ignore storage failures.
			}
		}
	}

	saveToken(next: string) {
		this.token = next.trim();
		setStoredToken(this.token);
	}
}

export const uiState = new UiState();
