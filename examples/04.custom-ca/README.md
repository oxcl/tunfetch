# Custom certificate authority

Shows the two TLS options: `tls` for the target server and `proxyTls` for an `https://` proxy.
Both take `ca` (one PEM string or an array of them) and `rejectUnauthorized`.

```sh
npm install
cp .dev.vars.example .dev.vars   # fill in your URLs and certificates
npm run dev
```

For a deployed Worker, store the certificates as secrets, e.g.
`npx wrangler secret put INTERNAL_CA_PEM < internal-ca.pem`.

Avoid `rejectUnauthorized: false` outside of local experiments: it turns certificate checking off.
