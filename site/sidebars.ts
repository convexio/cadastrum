import type { SidebarsConfig } from '@docusaurus/plugin-content-docs';

const sidebars: SidebarsConfig = {
	guides: [
		'index',
		{
			type: 'category',
			label: 'Get Started',
			collapsed: false,
			items: ['quickstart', 'explorer']
		},
		{
			type: 'category',
			label: 'Core Concepts',
			collapsed: false,
			items: ['connectors', 'reconciliation', 'enrichment']
		},
		{
			type: 'category',
			label: 'Integrations & Operations',
			collapsed: false,
			items: ['integrations', 'kubernetes']
		}
	]
};

export default sidebars;
