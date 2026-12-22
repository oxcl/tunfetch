# Forward requests

A small gateway Worker. Whatever arrives (method, headers, streamed body) is forwarded to
`ORIGIN_URL` through your proxy, and the origin's response is streamed straight back.

```sh
npm install
cp .dev.vars.example .dev.vars   # set PROXY_URL and ORIGIN_URL
npm run dev
curl -X POST --data-binary @big-file.bin http://localhost:8787/upload
```

The origin is fixed in configuration on purpose: a Worker that forwards to any URL a caller
chooses is an open relay.
