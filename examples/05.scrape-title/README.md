# Scrape a page with HTMLRewriter

Fetches a page through your proxy and extracts its title and links with Cloudflare's
`HTMLRewriter`. It shows that the `Response` from `tunfetch` works with the rest of the Workers
APIs.

```sh
npm install
cp .dev.vars.example .dev.vars   # set PROXY_URL (optionally TARGET_URL)
npm run dev
```
