const countFmt = new Intl.NumberFormat('en-US');

export function formatCount(value: number | null | undefined): string {
	if (value === null || value === undefined || Number.isNaN(value)) return '0';
	return countFmt.format(value);
}

export function formatTimestamp(iso: string | null | undefined): string {
	if (!iso) return '—';
	const d = new Date(iso);
	if (Number.isNaN(d.getTime())) return iso;
	return d.toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC');
}

export function formatOrgPath(parts: string[] | null | undefined): string {
	if (!parts || parts.length === 0) return '—';
	return parts.join(' / ');
}

export function formatJsonCompact(value: unknown): string {
	if (value === null || value === undefined) return '—';
	if (typeof value === 'string') return value;
	if (typeof value === 'number' || typeof value === 'boolean') return String(value);
	try {
		return JSON.stringify(value);
	} catch {
		return '—';
	}
}
