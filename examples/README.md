# Examples

Small Workers that use [tunfetch](../README.md). Each one is a normal Wrangler project that
installs `tunfetch-wasm` from npm:

```sh
cd 01.hello-world
npm install
cp .dev.vars.example .dev.vars   # fill in your proxy
npm run dev
```

| Example | Shows |
| --- | --- |
| [01.hello-world](./01.hello-world) | A request through a proxy, and the IP the target sees |
| [02.forward-requests](./02.forward-requests) | A gateway that streams requests and responses through a proxy |
| [03.proxy-fallback](./03.proxy-fallback) | Several proxies, with timeouts and fallback |
| [04.custom-ca](./04.custom-ca) | Your own certificate authority, for the target and for an `https://` proxy |
| [05.scrape-title](./05.scrape-title) | The response working with `HTMLRewriter` |
