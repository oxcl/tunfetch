# Hello world

Fetches an IP-echo service through your proxy and prints the address the target sees, so you can
check that the request really left through the proxy.

```sh
npm install
cp .dev.vars.example .dev.vars   # then put your proxy URL in it
npm run dev                      # open http://localhost:8787
```

For a deployed Worker, store the proxy URL as a secret: `npx wrangler secret put PROXY_URL`.
