import '@ops/docs-kit/compat';
import type { Config } from '@docusaurus/types';
import type * as Preset from '@docusaurus/preset-classic';
import type * as OpenApi from 'docusaurus-plugin-openapi-docs';
import {
	createCodeTheme,
	createConvexioFooter,
	createFasterFuture,
	createMermaidThemeConfig,
	LIGHT_CODE_COLORS
} from '@ops/docs-kit/config';
import { themes as prism } from 'prism-react-renderer';

const siteUrl = (process.env.CADASTRUM_SITE_URL ?? 'https://docs.cadastrum.dev').replace(/\/+$/, '');

const config: Config = {
	title: 'Cadastrum',
	tagline: 'Read-only operational entity and enrichment catalog on PostgreSQL',
	favicon: 'img/cadastrum-favicon.svg',
	url: siteUrl,
	baseUrl: process.env.CADASTRUM_SITE_BASE ?? '/',
	onBrokenLinks: 'throw',
	onBrokenAnchors: 'throw',
	future: createFasterFuture(),
	markdown: {
		format: 'detect',
		mermaid: true,
		hooks: {
			onBrokenMarkdownLinks: 'throw'
		}
	},
	i18n: { defaultLocale: 'en', locales: ['en'] },
	presets: [
		[
			'classic',
			{
				docs: {
					path: 'guides',
					routeBasePath: '/',
					sidebarPath: './sidebars.ts'
				},
				blog: false,
				theme: { customCss: './src/css/custom.css' }
			} satisfies Preset.Options
		]
	],
	plugins: [
		[
			'@docusaurus/plugin-content-docs',
			{
				id: 'reference',
				path: '../docs',
				routeBasePath: 'reference',
				sidebarPath: './sidebars.reference.ts',
				include: ['**/*.md'],
				exclude: ['dev/**']
			}
		],
		[
			'@docusaurus/plugin-content-docs',
			{
				id: 'api',
				path: 'api',
				routeBasePath: 'api',
				sidebarPath: './sidebars.api.ts',
				docItemComponent: '@theme/ApiItem'
			}
		],
		[
			'docusaurus-plugin-openapi-docs',
			{
				id: 'openapi',
				docsPluginId: 'api',
				config: {
					cadastrum: {
						specPath: '../docs/openapi.yaml',
						outputDir: 'api',
						sidebarOptions: { groupPathsBy: 'tag', categoryLinkSource: 'tag' }
					} satisfies OpenApi.Options
				}
			}
		]
	],
	themes: [
		'docusaurus-theme-openapi-docs',
		'@docusaurus/theme-mermaid',
		[
			'@easyops-cn/docusaurus-search-local',
			{
				hashed: true,
				indexPages: true,
				docsRouteBasePath: ['/', 'reference', 'api'],
				docsDir: ['guides', '../docs', 'api'],
				docsPluginIdForPreferredVersion: 'default',
				indexBlog: false,
				explicitSearchResultPath: true,
				searchContextByPaths: [
					{ label: 'Reference', path: 'reference' },
					{ label: 'API', path: 'api' }
				],
				highlightSearchTermsOnTargetPage: true
			}
		]
	],
	themeConfig: {
		colorMode: { respectPrefersColorScheme: true },
		tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 4 },
		navbar: {
			title: 'Cadastrum',
			logo: { alt: '', src: 'img/cadastrum-mark.svg' },
			items: [
				{ type: 'docSidebar', sidebarId: 'guides', position: 'left', label: 'Guides' },
				{ type: 'docSidebar', sidebarId: 'reference', docsPluginId: 'reference', position: 'left', label: 'Reference' },
				{ type: 'docSidebar', sidebarId: 'api', docsPluginId: 'api', position: 'left', label: 'API' },
				{ href: 'https://www.cadastrum.dev/', label: 'Website', position: 'right' },
				{ href: 'https://github.com/convexio/cadastrum', label: 'GitHub', position: 'right' }
			]
		},
		mermaid: createMermaidThemeConfig(),
		footer: createConvexioFooter({
			productName: 'Cadastrum',
			// TODO(docs-kit): restore `productOrigin: 'https://www.cadastrum.dev'` once
			// createConvexioFooter links /en/sicherheit for locale 'en' (needs a
			// @ops/docs-kit patch release after 0.2.2). With productOrigin the kit links
			// /en/security, which the website does not serve; without it the footer
			// falls back to the Convexio group trust page.
			columns: [
				{
					title: 'Documentation',
					items: [
						{ label: 'Overview', to: '/' },
						{ label: 'Quickstart', to: '/quickstart' },
						{ label: 'Architecture', to: '/reference/architecture' },
						{ label: 'Roadmap', to: '/reference/roadmap' }
					]
				},
				{
					title: 'Core Guides',
					items: [
						{ label: 'Connectors & Ingestion', to: '/connectors' },
						{ label: 'Reconciliation & Drift', to: '/reconciliation' },
						{ label: 'Enrichment Bundles', to: '/enrichment' },
						{ label: 'Ecosystem Integrations', to: '/integrations' }
					]
				},
				{
					title: 'Project',
					items: [
						{ label: 'API Reference', to: '/api/cadastrum-api' },
						{ label: 'Kubernetes & Helm', to: '/kubernetes' },
						{ label: 'Cadastrum Website', href: 'https://www.cadastrum.dev/' },
						{ label: 'GitHub', href: 'https://github.com/convexio/cadastrum' }
					]
				}
			]
		}),
		prism: {
			theme: createCodeTheme(prism.github, LIGHT_CODE_COLORS),
			darkTheme: createCodeTheme(prism.dracula),
			additionalLanguages: ['toml', 'bash', 'json', 'yaml', 'rust', 'sql', 'ini']
		}
	} satisfies Preset.ThemeConfig
};

export default config;
