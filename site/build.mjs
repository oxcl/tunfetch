// Builds the website: one page per language in i18n/, from template.html, into dist/.
// Run it with: node site/build.mjs
import { cpSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';

const HOME = 'https://oxcl.github.io/tunfetch/';
const REPO = 'https://github.com/oxcl/tunfetch';
const here = (path) => new URL(path, import.meta.url);
const ORDER = ['en', 'de', 'es', 'pt', 'ru', 'ar', 'fa', 'zh', 'ja', 'ko'];

// The strings that main.js needs
const SCRIPT = [
  'copy', 'copied', 'selected', 'copiedStatus', 'copyFailed', 'tcpByProxy', 'socksTunnel',
  'connectTunnel', 'tlsToProxy', 'tlsToSite', 'httpRequest', 'httpForwarded', 'readsAddress',
  'readsAll', 'passwordTls', 'passwordHttp', 'passwordSocks',
];
const LINKS = {
  '{rustls}': '<a href="https://github.com/rustls/rustls">rustls</a>',
  '{hyper}': '<a href="https://hyper.rs/">hyper</a>',
};

const template = readFileSync(here('template.html'), 'utf8');
const languages = ORDER.map((code) => ({
  code,
  path: code === 'en' ? '' : `${code}/`,
  text: JSON.parse(readFileSync(here(`i18n/${code}.json`), 'utf8')),
}));
if (readdirSync(here('i18n')).length !== languages.length) throw new Error('A language is missing from ORDER');
const keys = Object.keys(languages[0].text);

rmSync(here('dist'), { recursive: true, force: true });
mkdirSync(here('dist'));
for (const asset of ['fonts', 'icon.svg', 'og.jpg', 'style.css', 'main.js', 'tunnel.js']) {
  cpSync(here(asset), here(`dist/${asset}`), { recursive: true });
}

for (const { code, path, text } of languages) {
  const wrong = [...keys.filter((key) => !text[key]), ...Object.keys(text).filter((key) => !keys.includes(key))];
  if (wrong.length) throw new Error(`${code}.json: missing or unknown strings: ${wrong.join(', ')}`);

  const root = path ? '../' : '';
  const values = {
    root,
    url: HOME + path,
    readme: path ? `${REPO}/blob/main/docs/README.${code}.md` : `${REPO}#readme`,
    alternates: [
      ...languages.map((l) => `<link rel="alternate" hreflang="${l.text.lang}" href="${HOME}${l.path}">`),
      `<link rel="alternate" hreflang="x-default" href="${HOME}">`,
    ].join('\n'),
    languages: languages
      .map((l) => {
        const current = l.code === code ? ' aria-current="page"' : '';
        return `<li><a href="${root + l.path || './'}" lang="${l.text.lang}" hreflang="${l.text.lang}"${current}>${l.text.name}</a></li>`;
      })
      .join(''),
    strings: JSON.stringify(Object.fromEntries(SCRIPT.map((key) => [key, text[key]]))),
  };
  for (const key of keys) {
    values[key] = text[key]
      .replace(/`(.*?)`/g, '<code>$1</code>')
      .replace(/\{\w+\}/g, (name) => LINKS[name] ?? name);
  }
  const page = template.replace(/\{\{(\w+)\}\}/g, (_, key) => {
    if (!(key in values)) throw new Error(`template.html: unknown string ${key}`);
    return values[key];
  });
  mkdirSync(here(`dist/${path}`), { recursive: true });
  writeFileSync(here(`dist/${path}index.html`), page);
}
console.log(`Built ${languages.length} languages`);
