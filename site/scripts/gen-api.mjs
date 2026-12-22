import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const siteDir = path.resolve(here, '..');
const apiDir = path.join(siteDir, 'api');
const stampPath = path.join(apiDir, '.gen-stamp');

const inputs = [
	path.resolve(siteDir, '../docs/openapi.yaml'),
	path.join(siteDir, 'package.json')
];

const hash = createHash('sha256');
hash.update('cadastrum-gen-api-v1\0');
for (const file of inputs) {
	hash.update(path.relative(siteDir, file));
	hash.update('\0');
	hash.update(readFileSync(file));
	hash.update('\0');
}
const stamp = hash.digest('hex');

if (existsSync(stampPath) && readFileSync(stampPath, 'utf8').trim() === stamp) {
	console.log(`[gen:api] up to date (${stamp.slice(0, 12)})`);
	process.exit(0);
}

rmSync(apiDir, { recursive: true, force: true });
mkdirSync(apiDir, { recursive: true });
const docusaurusBin = path.join(siteDir, 'node_modules', '.bin', 'docusaurus');
execFileSync(docusaurusBin, ['gen-api-docs', 'all'], { cwd: siteDir, stdio: 'inherit' });
writeFileSync(stampPath, `${stamp}\n`, 'utf8');
