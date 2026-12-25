import { createTunnel, LENGTH } from './tunnel.js';

/* Scroll position to camera position */

const still = matchMedia('(prefers-reduced-motion: reduce)');
const stops = [...document.querySelectorAll('[data-z]')];
const canvas = document.getElementById('scene');
const tunnel = createTunnel(canvas);
const exit = document.getElementById('exit');
const behind = document.getElementById('behind');
const ahead = document.getElementById('ahead');

let route = [];
let words = [];
let current = null;
let target = null;
let packet = null;
let last = 0;
let queued = false;
let scale = Math.min(devicePixelRatio, 1.5);
let slow = 0;

function measure() {
  const view = innerHeight;
  const narrow = innerWidth < 800;
  route = stops.map((el) => {
    const box = el.getBoundingClientRect();
    const top = box.top + scrollY;
    const { z, x, y } = el.dataset;
    const first = el.id === 'top';
    const out = el.classList.contains('out');
    return {
      // The camera holds still while a section is being read, and travels between them
      from: first ? 0 : top - view * (out ? 0.35 : 0.3),
      to: first ? view * 0.15 : Math.max(top - view * 0.3, top + box.height - view * 0.8),
      z: +z,
      // On a narrow screen the text sits above the scene, not beside it
      x: narrow ? 0 : +x,
      y: narrow && first ? -0.3 : narrow && out ? -0.4 : +y,
    };
  });
  words = [...document.querySelectorAll('.text, .panel')].map((el) => {
    const box = el.getBoundingClientRect();
    return [box.top + scrollY, box.bottom + scrollY];
  });
  tunnel?.resize(scale);
  update();
}

const ease = (t) => t * t * (3 - 2 * t);

function locate(scroll) {
  // A slow crawl through a section, so the lamps still move while you scroll it
  const crawl = 2.2;
  for (let i = 0; i < route.length; i++) {
    const stop = route[i];
    const move = i === 0 || i === route.length - 1 ? 0 : crawl;
    if (scroll <= stop.to || i === route.length - 1) {
      const p = Math.min(1, Math.max(0, (scroll - stop.from) / (stop.to - stop.from || 1)));
      return { z: stop.z + move * p, x: stop.x, y: stop.y };
    }
    const next = route[i + 1];
    if (scroll < next.from) {
      let p = (scroll - stop.to) / (next.from - stop.to);
      if (still.matches) p = Math.round(p);
      const e = ease(p);
      return {
        z: stop.z + move + (next.z - stop.z - move) * p,
        x: stop.x + (next.x - stop.x) * e,
        y: stop.y + (next.y - stop.y) * e,
      };
    }
  }
}

function update() {
  target = locate(scrollY);
  if (!current || still.matches) current = { ...target };
  const metres = Math.round((target.z / LENGTH) * 340);
  // The sign hangs from the top, and hides when there is text to cover
  const covered = words.some(([top, bottom]) => top < scrollY + 90 && bottom > scrollY);
  const within = !covered && target.z > 1 && target.z < LENGTH - 1;
  exit.classList.toggle('on', within);
  if (within) {
    behind.textContent = metres;
    ahead.textContent = 340 - metres;
  }
  request();
}

function request() {
  if (queued || !tunnel) return;
  queued = true;
  requestAnimationFrame(frame);
}

function frame(now) {
  queued = false;
  const dt = Math.min(0.05, (now - last) / 1000 || 0.016);
  // Lower the resolution if the graphics card can't keep up
  if (last && now - last > 34 && now - last < 400) slow++;
  else slow = Math.max(0, slow - 0.25);
  if (slow > 12 && scale > 0.5) {
    scale *= 0.75;
    slow = 0;
    tunnel.resize(scale);
  }
  last = now;

  const k = 1 - Math.exp(-dt * 7);
  let moving = false;
  for (const key of ['z', 'x', 'y']) {
    const gap = target[key] - current[key];
    if (Math.abs(gap) > 0.0004) {
      current[key] += gap * k;
      moving = true;
    } else current[key] = target[key];
  }

  let glow = 0;
  if (packet) {
    packet.t += dt;
    packet.z += dt * (6 + packet.t * 26);
    glow = Math.min(1, packet.t * 5);
    if (packet.z > LENGTH) packet = null;
  }
  tunnel.draw({ ...current, packet: packet?.z ?? 0, glow: packet ? glow : 0 });
  if (moving || packet) request();
  else last = 0;
}

/** Sends a light down the tunnel, ahead of the camera. */
function send() {
  if (!tunnel || still.matches || current.z > LENGTH - 4) return;
  packet = { z: Math.max(0.5, current.z + 1.5), t: 0 };
  request();
}

/* Route planner */

const form = document.getElementById('route');
const code = document.querySelector('#code code');
const pipes = document.getElementById('pipes');
const factProxy = document.getElementById('fact-proxy');
const factPassword = document.getElementById('fact-password');
const PORTS = { http: 8080, https: 8443, socks5: 1080 };

function plan(proxy, site) {
  const secure = site === 'https';
  // Without a tunnel, the proxy receives the request and passes it on
  const forwarded = !secure && proxy !== 'socks5';
  const rows = [[['a', 'TCP'], ['b dim', 'TCP, opened by the proxy']]];
  if (proxy === 'https') rows.push([['a ice', 'TLS to the proxy']]);
  if (proxy === 'socks5') rows.push([['a amber', 'SOCKS5 tunnel']]);
  else if (secure) rows.push([['a amber', 'CONNECT tunnel']]);
  if (secure) rows.push([['ab ice', 'TLS to the site']]);
  rows.push(
    forwarded
      ? [['a paper', 'HTTP request'], ['b paper', 'Passed on by the proxy']]
      : [['ab paper', 'HTTP request']],
  );
  return {
    rows,
    proxyReads: secure
      ? 'Only the address, example.com:443. The rest is encrypted.'
      : 'Everything: the address, headers and body. So can anyone between it and the site.',
    password:
      proxy === 'https'
        ? 'Encrypted, inside the TLS connection to the proxy.'
        : proxy === 'http'
          ? 'Unencrypted, in a request header.'
          : 'Unencrypted, as SOCKS5 sends it.',
  };
}

function span(className, text) {
  const el = document.createElement('span');
  el.className = className;
  el.textContent = text;
  return el;
}

function show() {
  const { proxy, site } = Object.fromEntries(new FormData(form));
  const { rows, proxyReads, password } = plan(proxy, site);
  code.replaceChildren(
    span('k', 'const'), ' res = ', span('k', 'await'), ' tunfetch(',
    span('s', `"${site}://example.com/"`), ', {\n  proxy: ',
    span('s', `"${proxy}://user:pass@proxy.example.net:${PORTS[proxy]}"`), ',\n});',
  );
  pipes.replaceChildren(
    ...rows.map((row, i) => {
      const li = document.createElement('li');
      li.style.setProperty('--i', i);
      li.append(...row.map(([kind, text]) => span(`pipe ${kind}`, text)));
      return li;
    }),
  );
  factProxy.textContent = proxyReads;
  factPassword.textContent = password;
}

form.addEventListener('change', () => {
  show();
  send();
});
form.addEventListener('submit', (event) => event.preventDefault());
show(); // a reload can restore an earlier choice

/* Copy buttons */

const status = document.getElementById('status');
for (const button of document.querySelectorAll('[data-copy]')) {
  let timer;
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(button.dataset.copy);
      button.textContent = 'Copied';
      status.textContent = 'Copied to the clipboard';
      send();
    } catch {
      getSelection().selectAllChildren(button.previousElementSibling);
      button.textContent = 'Selected';
      status.textContent = 'Could not copy. The command is selected instead.';
    }
    clearTimeout(timer);
    timer = setTimeout(() => {
      button.textContent = 'Copy';
      status.textContent = '';
    }, 2000);
  });
}

/* Start */

if (tunnel) document.documentElement.classList.add('webgl');
canvas.addEventListener('webglcontextlost', () => document.documentElement.classList.remove('webgl'));
addEventListener('scroll', update, { passive: true });
still.addEventListener('change', update);
new ResizeObserver(measure).observe(document.body);
addEventListener('resize', measure);
measure();
