// The OpenAPI theme ships CommonJS: parse each file as what it is.
module.exports = {
	presets: [require.resolve('@docusaurus/core/lib/babel/preset')],
	sourceType: 'unambiguous'
};
