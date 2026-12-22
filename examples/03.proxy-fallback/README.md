# Proxy fallback

Takes a comma separated list of proxies (`PROXY_LIST`), picks them in random order and moves on to
the next one when a proxy fails, times out (`AbortSignal.timeout`) or answers with a 5xx status.

```sh
npm install
cp .dev.vars.example .dev.vars   # list your proxies, mixing socks5://, http:// and https:// is fine
npm run dev
```
