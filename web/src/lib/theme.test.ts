import { readFileSync } from 'node:fs';
import { evaluateContrast, parseThemeTokens } from '@ops/ui-invariants/contrast';
import { describe, expect, it } from 'vitest';
import { formatCount, formatOrgPath, formatTimestamp } from './format';

describe('theme WCAG 2.2 AA contrast', () => {
	it('passes text, tinted badge, and UI mark contrast in light and dark themes', () => {
		const palette = readFileSync(new URL('../../../branding/palette.css', import.meta.url), 'utf8');
		const appCss = readFileSync(new URL('../app.css', import.meta.url), 'utf8');
		const themes = parseThemeTokens(`${palette}\n${appCss}`);
		const { failures } = evaluateContrast(themes, {
			text: [
				['foreground', ['background', 'card']],
				['muted-foreground', ['background', 'card']],
				['primary-foreground', ['primary']],
				['destructive-foreground', ['destructive']]
			],
			tinted: [
				['success', 0.1, 0.15],
				['warning', 0.1, 0.15],
				['destructive', 0.1, 0.2]
			],
			marks: [
				['input', ['background', 'card']],
				['ring', ['background', 'card']]
			]
		});
		expect(failures).toEqual([]);
	});
});

describe('format helpers', () => {
	it('formats counts, timestamps, and org paths deterministically', () => {
		expect(formatCount(12345)).toBe('12,345');
		expect(formatCount(null)).toBe('0');
		expect(formatOrgPath(['prod', 'payments'])).toBe('prod / payments');
		expect(formatOrgPath([])).toBe('—');
		expect(formatTimestamp('2026-12-21T12:34:56Z')).toBe('2026-12-21 12:34:56 UTC');
	});
});
