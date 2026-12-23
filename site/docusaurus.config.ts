import type { Config } from '@docusaurus/types';
import type * as Preset from '@docusaurus/preset-classic';
import type * as OpenApi from 'docusaurus-plugin-openapi-docs';
import { themes as prism } from 'prism-react-renderer';

const siteUrl = (process.env.CADASTRUM_SITE_URL ?? 'https://docs.cadastrum.dev').replace(/\/+$/, '');

const lightCodeColors: Record<string, string> = {
	'#36acaa': '#167875',
	'#00a4db': '#006e96',
	'#d73a49': '#bd2c3c',
	'#e3116c': '#bd0e5a'
};

const codeTheme = (theme: typeof prism.github, colors: Record<string, string> = {}) => ({
	...theme,
	plain: {
		...theme.plain,
		color: 'var(--cad-docs-foreground)',
		backgroundColor: 'var(--cad-docs-code-background)'
	},
	styles: [
		...theme.styles.map(({ types, style }) => ({
			types,
			style: { ...style, ...(style.color && { color: colors[style.color] ?? style.color }) }
		})),
		{
			types: ['comment', 'prolog', 'doctype', 'cdata'],
			style: { color: 'var(--cad-docs-muted-foreground)' }
		}
	]
});

const config: Config = {
	title: 'Cadastrum',
	tagline: 'Read-only operational entity and enrichment catalog on PostgreSQL',
	favicon: 'img/cadastrum-favicon.svg',
	url: siteUrl,
	baseUrl: process.env.CADASTRUM_SITE_BASE ?? '/',
	onBrokenLinks: 'throw',
	onBrokenAnchors: 'throw',
	future: {
		v4: {
			removeLegacyPostBuildHeadAttribute: true
		},
		faster: {
			swcJsLoader: true,
			swcJsMinimizer: true,
			swcHtmlMinimizer: true,
			lightningCssMinimizer: true,
			mdxCrossCompilerCache: true,
			rspackBundler: true,
			rspackPersistentCache: true,
			ssgWorkerThreads: true,
			gitEagerVcs: false
		}
	},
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
		mermaid: { theme: { light: 'neutral', dark: 'dark' } },
		footer: {
			style: 'dark',
			logo: { alt: '', src: 'img/cadastrum-mark.svg', width: 32, height: 32 },
			links: [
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
						{ label: 'GitHub', href: 'https://github.com/convexio/cadastrum' },
						{ label: 'Convexio', href: 'https://www.convexio.de/' }
					]
				}
			],
			copyright: `© ${new Date().getFullYear()} Convexio GmbH · Cadastrum`
		},
		prism: {
			theme: codeTheme(prism.github, lightCodeColors),
			darkTheme: codeTheme(prism.dracula),
			additionalLanguages: ['toml', 'bash', 'json', 'yaml', 'rust', 'sql', 'ini']
		}
	} satisfies Preset.ThemeConfig
};

export default config;
