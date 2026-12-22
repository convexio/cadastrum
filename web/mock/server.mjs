import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.dirname(fileURLToPath(import.meta.url));
const buildDir = path.resolve(root, '../build');
const port = Number(process.env.MOCK_PORT || 4179);

const MIME = {
	'.html': 'text/html; charset=utf-8',
	'.js': 'text/javascript; charset=utf-8',
	'.css': 'text/css; charset=utf-8',
	'.json': 'application/json; charset=utf-8',
	'.svg': 'image/svg+xml',
	'.woff2': 'font/woff2'
};

const FIXTURES = {
	snapshot: {
		id: '01950000-0000-7000-8000-000000000002',
		number: 2,
		activated_at: '2026-12-22T06:00:00Z',
		counts: { entities: 2, services: 1, drifts: 1, quality_issues: 1, edges: 1 },
		changes: { created: 1, updated: 1, removed: 0 },
		report: {}
	},
	snapshots: [
		{
			id: '01950000-0000-7000-8000-000000000003',
			number: 3,
			state: 'active',
			activated_at: '2026-12-22T06:00:00Z',
			counts: { entities: 3, services: 1, drifts: 1, quality_issues: 1 },
			changes: { created: 1, updated: 1, removed: 0 }
		},
		{
			id: '01950000-0000-7000-8000-000000000002',
			number: 2,
			state: 'superseded',
			activated_at: '2026-12-22T00:00:00Z',
			counts: { entities: 2, services: 1, drifts: 2, quality_issues: 1 },
			changes: { created: 1, updated: 0, removed: 0 }
		},
		{
			id: '01950000-0000-7000-8000-000000000001',
			number: 1,
			state: 'superseded',
			activated_at: '2026-12-21T18:00:00Z',
			counts: { entities: 1, services: 1, drifts: 0, quality_issues: 0 },
			changes: { created: 1, updated: 0, removed: 0 }
		}
	],
	diff: {
		from_number: 1,
		to_number: 2,
		added: [{ entity_id: 'cmdb/hv01', name: 'hv01.example.internal', class: 'host', changed_fields: [] }],
		removed: [],
		updated: [{ entity_id: 'cmdb/app01', name: 'app01.example.internal', class: 'host', changed_fields: ['attr.os'] }],
		drift_delta: 1,
		quality_delta: 1
	},
	entities: [
		{
			id: 'cmdb/app01',
			name: 'app01.example.internal',
			class: 'host',
			source_type: 'cmdb_ci_linux_server',
			subtype: 'vm',
			state: 'present',
			owner_group: 'team-payments',
			owner_group_source: 'cmdb',
			org_path: ['prod', 'payments'],
			attrs: { os: 'Linux', environment: 'prod', region: 'eu-central' },
			provenance: { name: 'cmdb', class: 'cmdb', owner_group: 'cmdb', org_path: 'cmdb', 'attr.os': 'ldap', 'attr.environment': 'cmdb', 'attr.region': 'infoblox' }
		},
		{
			id: 'cmdb/hv01',
			name: 'hv01.example.internal',
			class: 'host',
			source_type: 'hypervisor',
			subtype: null,
			state: 'present',
			owner_group: 'team-platform',
			owner_group_source: 'cmdb',
			org_path: ['prod', 'platform'],
			attrs: { environment: 'prod', region: 'eu-central' },
			provenance: { name: 'cmdb', class: 'cmdb', owner_group: 'cmdb', org_path: 'cmdb' }
		}
	],
	services: [
		{
			id: 'cmdb/svc-payments',
			name: 'Payments Core',
			criticality: 4,
			hours: '24x7',
			owner_group: 'team-payments',
			owner_group_source: 'cmdb',
			itsm_ref: 'SVC001',
			parent_id: null,
			org_path: ['prod', 'payments'],
			attrs: {}
		}
	],
	drifts: [
		{
			entity_id: 'cmdb/app01',
			source: 'aap',
			source_ref: 'aap-host-7',
			field_path: 'cpu',
			desired: 4,
			actual: 2
		}
	],
	quality: [
		{
			source: 'infoblox',
			kind: 'duplicate_ip',
			entity_id: 'cmdb/app01',
			detail: { ip: '10.20.0.10', count: 2 }
		}
	],
	changes: [
		{
			id: 1,
			snapshot_number: 2,
			entity_id: 'cmdb/hv01',
			change_kind: 'created',
			old_state: null,
			new_state: 'present',
			diff: {},
			changed_at: '2026-12-22T06:00:00Z'
		}
	],
	imports: [
		{
			id: '01950000-0000-7000-8000-000000000010',
			source: 'cmdb',
			source_kind: 'sql',
			state: 'accepted',
			counts: { entities: 2 },
			report: null,
			started_at: '2026-12-22T05:59:50Z',
			finished_at: '2026-12-22T05:59:55Z'
		}
	]
};

function sendJson(res, status, data) {
	res.writeHead(status, { 'content-type': 'application/json; charset=utf-8' });
	res.end(JSON.stringify(data));
}

const server = http.createServer((req, res) => {
	const url = new URL(req.url || '/', `http://127.0.0.1:${port}`);
	const p = url.pathname;

	if (p === '/healthz') return sendJson(res, 200, { status: 'ok', version: '0.1.0' });
	if (p === '/api/v1/snapshots/active') return sendJson(res, 200, FIXTURES.snapshot);
	if (p === '/api/v1/snapshots') return sendJson(res, 200, FIXTURES.snapshots);
	if (p === '/api/v1/snapshots/diff') return sendJson(res, 200, FIXTURES.diff);
	if (p === '/api/v1/entities') return sendJson(res, 200, { total: FIXTURES.entities.length, items: FIXTURES.entities });
	if (p.startsWith('/api/v1/entities/') && p.endsWith('/blast-radius')) {
		const id = decodeURIComponent(p.slice('/api/v1/entities/'.length, -'/blast-radius'.length));
		return sendJson(res, 200, {
			root_entity_id: id,
			affected_entities: ['cmdb/svc-payments'],
			affected_services: ['cmdb/svc-payments'],
			affected_org_paths: [['prod', 'payments']]
		});
	}
	if (p.startsWith('/api/v1/entities/') && p.endsWith('/subgraph')) {
		const id = decodeURIComponent(p.slice('/api/v1/entities/'.length, -'/subgraph'.length));
		const depth = Number(url.searchParams.get('depth') || '2');
		const nodes = [
			{ id: 'cmdb/svc-payments', name: 'Payments Core', class: 'service', state: 'present', owner_group: 'team-payments', org_path: ['prod', 'payments'], hop: -1 },
			{ id, name: 'app01.example.internal', class: 'host', state: 'present', owner_group: 'team-payments', org_path: ['prod', 'payments'], hop: 0 },
			{ id: 'cmdb/hv01', name: 'hv01.example.internal', class: 'host', state: 'present', owner_group: 'team-platform', org_path: ['prod', 'platform'], hop: 1 }
		];
		const edges = [
			{ from_id: 'cmdb/svc-payments', to_id: id, kind: 'depends_on', source: 'cmdb', attrs: { tier: 'critical' } },
			{ from_id: id, to_id: 'cmdb/hv01', kind: 'runs_on', source: 'cmdb', attrs: { cluster: 'eu-central' } }
		];
		if (depth >= 2) {
			nodes.push({ id: 'k8s/cluster-eu', name: 'eu-central-cluster', class: 'cluster', state: 'present', owner_group: 'team-platform', org_path: ['prod', 'platform'], hop: 2 });
			edges.push({ from_id: 'cmdb/hv01', to_id: 'k8s/cluster-eu', kind: 'belongs_to', source: 'k8s', attrs: {} });
		}
		return sendJson(res, 200, { root_entity_id: id, depth, nodes, edges, truncated: false });
	}
	if (p.startsWith('/api/v1/entities/')) {
		const id = decodeURIComponent(p.slice('/api/v1/entities/'.length));
		const ent = FIXTURES.entities.find((e) => e.id === id) || FIXTURES.entities[0];
		return sendJson(res, 200, {
			entity: ent,
			aliases: [
				{ alias: 'app01.example.internal', kind: 'fqdn' },
				{ alias: '10.20.0.10', kind: 'ip' }
			],
			records: [{ source: 'cmdb', source_ref: 'app01', entity_id: ent.id, desired_spec: { cpu: 4 }, actual_result: { cpu: 2 }, observed_at: '2026-12-22T05:59:00Z' }],
			outbound_edges: [{ from_id: 'cmdb/app01', to_id: 'cmdb/hv01', kind: 'runs_on', source: 'cmdb', attrs: {} }],
			inbound_edges: [],
			services: ['cmdb/svc-payments'],
			drifts: FIXTURES.drifts
		});
	}
	if (p === '/api/v1/services') return sendJson(res, 200, FIXTURES.services);
	if (p === '/api/v1/drifts') return sendJson(res, 200, FIXTURES.drifts);
	if (p === '/api/v1/quality') return sendJson(res, 200, FIXTURES.quality);
	if (p === '/api/v1/changes') return sendJson(res, 200, FIXTURES.changes);
	if (p === '/api/v1/imports') return sendJson(res, 200, FIXTURES.imports);

	const rel = p === '/' ? 'index.html' : p.replace(/^\/+/, '');
	let filePath = path.join(buildDir, rel);
	if (!filePath.startsWith(buildDir) || !fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
		filePath = path.join(buildDir, 'index.html');
	}
	const ext = path.extname(filePath);
	res.writeHead(200, { 'content-type': MIME[ext] || 'application/octet-stream' });
	fs.createReadStream(filePath).pipe(res);
});

server.listen(port, '127.0.0.1', () => {
	console.log(`cadastrum mock server listening on http://127.0.0.1:${port}`);
});
