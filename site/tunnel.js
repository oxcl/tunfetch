// The scene behind the page: a mountain at dusk, a road tunnel, and a lake in the morning.
// One fragment shader, no libraries. It draws a frame only when something has changed.

const VERTEX = `attribute vec2 a; void main(){ gl_Position = vec4(a, 0., 1.); }`;

const FRAGMENT = `
precision highp float;
uniform vec2 res;
uniform vec2 shift;   // moves the vanishing point, in screen heights
uniform float cz;     // camera position along the tunnel
uniform float pk;     // position of the packet of light
uniform float pkOn;

const float L = 80.;      // tunnel length; its radius is 1
const float FL = -.62;    // road surface
const float F = 1.1;      // focal length
const float S = 2.6;      // lamp spacing

float hash(float n){ return fract(sin(n * 127.1) * 43758.5453); }
float hash2(vec2 p){ return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float noise1(float x){
  float i = floor(x), f = fract(x);
  return mix(hash(i), hash(i + 1.), f * f * (3. - 2. * f));
}
float noise(vec2 p){
  vec2 i = floor(p), f = fract(p);
  f = f * f * (3. - 2. * f);
  return mix(mix(hash2(i), hash2(i + vec2(1, 0)), f.x),
             mix(hash2(i + vec2(0, 1)), hash2(i + vec2(1, 1)), f.x), f.y);
}
// A mountain outline: sharp peaks with smaller peaks on their sides
float ridge(float x){
  float h = 0., a = .5;
  for (int i = 0; i < 6; i++) {
    float f = fract(x);
    float k = mix(hash(floor(x)), hash(floor(x) + 1.), f);
    h += a * k;
    x = x * 2.03 + 17.3;
    a *= .5;
  }
  return h;
}

// The same outline without the small peaks, for the large faces of a mountain
float outline(float x){
  float h = 0., a = .5;
  for (int i = 0; i < 4; i++) {
    float f = fract(x);
    h += a * mix(hash(floor(x)), hash(floor(x) + 1.), f);
    x = x * 2.03 + 17.3;
    a *= .5;
  }
  return h;
}

// The view outside, as a layered poster. v is the direction (x/z, y/z), day is 0 or 1.
vec3 outside(vec2 v, float day){
  float water = 0.;
  if (v.y < 0. && day > .5) {
    water = 1.;
    float d = -v.y;
    v.x += (noise(vec2(v.x * 16., 5. / (d + .015))) - .5) * .05 * smoothstep(0., .25, d);
    v.y = d * 1.05;
  }
  float e = v.y;
  vec3 duskSky = mix(vec3(.93, .58, .44), vec3(.42, .29, .44), smoothstep(.0, .17, e));
  duskSky = mix(duskSky, vec3(.105, .135, .27), smoothstep(.1, .42, e));
  duskSky = mix(duskSky, vec3(.045, .065, .15), smoothstep(.35, .85, e));
  vec3 daySky = mix(vec3(1., .93, .8), vec3(.79, .89, .93), smoothstep(.02, .3, e));
  daySky = mix(daySky, vec3(.5, .73, .87), smoothstep(.22, .85, e));
  vec2 sun = v - vec2(.52, .3);
  daySky += vec3(1., .8, .45) * .1 * exp(-dot(sun, sun) * 14.);
  daySky = mix(daySky, vec3(1.03, 1.01, .97), smoothstep(.043, .041, length(sun)));
  vec3 c = mix(duskSky, daySky, day);
  // stars, in the darkest part of the dusk
  vec2 g = floor(v * 90.);
  float star = step(.988, hash2(g)) * smoothstep(.14, 0., length(fract(v * 90.) - .5));
  c += star * (1. - day) * smoothstep(.28, .6, e) * .8;

  for (int i = 0; i < 4; i++) {
    float n = float(i);
    float freq = 1.7 + n * .75;
    float x = v.x * freq + 3.7 + n * 11.3 + day * 5.2;
    float h = ridge(x) * (.44 - n * .085) - .035 - n * .012;
    if (e < h) {
      float depth = n / 3.;
      vec3 rock = mix(mix(vec3(.47, .36, .48), vec3(.075, .09, .17), depth),
                      mix(vec3(.56, .7, .8), vec3(.13, .27, .32), depth), day);
      // light falls on the slopes that face the low sun
      float down = h - e;
      float bend = x + (ridge(e * 26. + n * 5.) - .5) * .11 + down * (hash(floor(x * 2.)) - .5) * 1.6;
      float sl = outline(bend + .03) - outline(bend - .03);
      float lit = smoothstep(-.006, .006, day > .5 ? -sl : sl);
      rock *= mix(1., mix(.84, 1.12, lit), n < 1.5 ? 1. : .25);
      // the snow line is jagged, and lower on the shaded side
      float cap = (.12 - n * .045) * (.25 + 1.5 * ridge(x * 4.3 + down * 7. + 2.)) - .03;
      float snow = smoothstep(cap, cap - .004, down) * step(n, 1.5) * smoothstep(.07, .16, h);
      vec3 white = mix(mix(vec3(.6, .46, .56), vec3(.98, .72, .62), lit),
                       mix(vec3(.72, .83, .91), vec3(1., .98, .94), lit), day);
      c = mix(rock, white, snow);
      // haze gathers in the valleys
      vec3 haze = mix(vec3(.66, .44, .47), vec3(.93, .93, .88), day);
      c = mix(c, haze, (1. - depth * .75) * .75 * smoothstep(h * .75 + .02, -.02, e));
    }
  }
  if (water > .5) c = c * vec3(.74, .85, .88) + vec3(.0, .012, .02);
  return c;
}

vec3 lampColour(float z){
  float cave = smoothstep(38., 43., z) * smoothstep(60., 55., z);
  return mix(vec3(1., .52, .15), vec3(.2, .58, 1.), cave);
}

// How much of the lamp row covers this point. w is the size of a pixel along the tunnel.
float lamps(vec3 p, float w, float soft){
  float across = abs(abs(p.x) - .5);
  float row = smoothstep(.05 + soft, .03 - soft * .3, across) * step(.5, p.y);
  float d = abs(fract(p.z / S) - .5) * S;
  float near = smoothstep(.42 + w, .42 - w, d);
  return row * mix(near, .32, smoothstep(.3, 1.6, w)) * step(0., p.z) * step(p.z, L);
}

vec3 lampLight(vec3 p, vec3 n){
  float sum = 0.;
  float cell = floor(p.z / S);
  for (int i = -1; i <= 1; i++) {
    float z = (cell + float(i) + .5) * S;
    float on = step(0., z) * step(z, L);
    for (int j = 0; j < 2; j++) {
      vec3 d = vec3(j == 0 ? -.5 : .5, .84, z) - p;
      float q = dot(d, d);
      sum += on * (max(dot(n, d), 0.) * .8 + .1) / (q * sqrt(q) + .12);
    }
  }
  return lampColour(p.z) * sum;
}

float line(float x, float every, float w, float px){
  float d = abs(fract(x / every + .5) - .5) * every;
  return smoothstep(w + px, w, d) * clamp(w * 2. / px, 0., 1.);
}

float toWall(vec2 o, vec2 d){
  float a = dot(d, d) + 1e-7, b = dot(o, d), c = dot(o, o) - 1.;
  return (-b + sqrt(max(b * b - a * c, 0.))) / a;
}

vec3 tone(vec3 c){ return pow(1. - exp(-c * 1.25), vec3(.8)); }

vec3 inside(vec3 ro, vec3 rd, out float dist){
  float t = toWall(ro.xy, rd.xy);
  bool road = false;
  if (rd.y < 0.) {
    float tf = (FL - ro.y) / rd.y;
    if (tf < t) { t = tf; road = true; }
  }
  dist = t;
  vec3 p = ro + rd * t;
  if (p.z > L) { dist = 1e4; return outside(rd.xy / rd.z, 1.); }

  float slant = road ? abs(rd.y) : length(rd.xy);
  float w = t / (res.y * F * max(slant, .002));
  vec3 n = road ? vec3(0, 1, 0) : vec3(-p.xy, 0);
  vec3 light = lampLight(p, n);
  // daylight reaches in from both ends
  light += vec3(.2, .26, .5) * .7 * exp(-p.z * .9);
  light += vec3(.9, .97, 1.) * 2.4 * exp(-(L - p.z) * .42);
  vec3 q = vec3(0., -.4, pk) - p;
  light += pkOn * vec3(.75, .9, 1.) * .5 / (dot(q, q) + .1);

  vec3 c;
  if (road) {
    float grit = noise(p.xz * vec2(60., 24.));
    float x = abs(p.x);
    float mark = line(p.z, 2.6, .5, w) * smoothstep(.02, .012, x);
    mark += smoothstep(.014, .008, abs(x - .57));
    float kerb = smoothstep(.64, .645, x);
    vec3 albedo = mix(vec3(.05 + .025 * grit), vec3(.75), clamp(mark, 0., 1.) * .8);
    albedo = mix(albedo, vec3(.2), kerb);
    c = albedo * light * .62;
    c += lampColour(p.z) * .16 * exp(-p.z * .5) * (1. - kerb);
    // the road is wet: it mirrors the lamps
    if (kerb < .5) {
      float rough = noise(p.xz * vec2(16., 5.));
      vec3 r = normalize(vec3(rd.x + (rough - .5) * .02, -rd.y, rd.z));
      vec3 m = p + r * toWall(p.xy, r.xy);
      float f = .08 + .7 * pow(1. - abs(rd.y), 6.);
      float open = smoothstep(L - 1.5, L + 2.5, m.z + rough);
      c += (1. - open) * lamps(m, w * .5 + .75, .16) * lampColour(m.z) * 2.6 * f * (.35 + .65 * rough);
      c += open * vec3(.8, .92, 1.) * f * .42;
    }
  } else {
    float ang = atan(p.x, p.y);
    float ringId = floor(p.z / 1.3);
    float seam = line(p.z, 1.3, .012, w);
    float seg = line(ang + mod(ringId, 2.) * .26, .5236, .007, w * .02 + .003);
    float grain = noise(vec2(ang * 9., p.z * 3.)) * .5 + noise(vec2(ang * 40., p.z * 14.)) * .5;
    vec3 albedo = vec3(.27, .255, .24) * (.72 + .5 * grain * smoothstep(1.5, .1, w))
                * (.92 + .16 * hash(ringId));
    albedo *= 1. - .55 * max(seam, seg * smoothstep(.8, .1, w));
    // pale enamel panels along the lower walls
    float panel = smoothstep(-.02, -.03, p.y);
    float gap = max(line(p.z, .65, .006, w), smoothstep(.012, .004, abs(p.y + .32)));
    albedo = mix(albedo, vec3(.62) * (1. - .5 * gap), panel);
    albedo *= 1. - .7 * smoothstep(.016, .008, abs(p.y + .012));
    c = albedo * light * .5;
    c += lamps(p, w, 0.) * lampColour(p.z) * 4.5;
    // reflectors along the kerb
    float dotz = smoothstep(.05 + w, .05, abs(fract(p.z / 1.3) - .5) * 1.3);
    c += vec3(1., .95, .85) * 1.4 * dotz * smoothstep(.02, .01, abs(p.y + .56)) * smoothstep(1.2, .2, w);
  }
  float fog = 1. - exp(-t * .045);
  c = mix(c, lampColour(min(p.z, ro.z + 14.)) * .085, fog);
  return tone(c);
}

vec3 portal(vec3 ro, vec3 rd, out float dist){
  dist = 1e4;
  float t = -ro.z / rd.z;
  vec3 p = ro + rd * t;
  if (rd.y < 0.) {
    float tf = (FL - ro.y) / rd.y;
    if (tf < t) {
      vec3 g = ro + rd * tf;
      dist = tf;
      float x = abs(g.x), w = tf / (res.y * F * abs(rd.y));
      float road = smoothstep(.8, .78, x);
      vec3 c = mix(vec3(.2, .2, .33), vec3(.07, .075, .125), road);
      c *= .85 + .3 * noise(g.xz * vec2(5., 2.));
      float mark = line(g.z, 2.6, .5, w) * smoothstep(.022, .014, x) + smoothstep(.016, .01, abs(x - .7));
      c = mix(c, vec3(.5, .47, .55), clamp(mark, 0., 1.) * .75);
      // lamplight spills out of the portal
      c += vec3(1., .5, .16) * .34 * exp(g.z * .5) * exp(-x * x * 1.6) * (.55 + road * .45);
      return c;
    }
  }
  float r = length(p.xy);
  if (r < 1.) return inside(ro, rd, dist);

  float hill = 2.5 * smoothstep(-6.4, .2, p.x) + 1.7 * smoothstep(0., 5., p.x) - .8
             + (ridge(p.x * .7 + 4.) - .5) * 1.1;
  float wall = step(abs(p.x), 1.95 + (1.4 - p.y) * .16) * step(p.y, 1.4);
  if (wall < .5 && p.y > hill) return outside(rd.xy / rd.z, 0.);
  dist = t;
  vec3 c;
  if (wall > .5) {
    // dressed stone, a coping on top and a ring around the opening
    vec2 b = vec2(p.x / .42, p.y / .2);
    b.x += mod(floor(b.y), 2.) * .5;
    vec2 f = abs(fract(b) - .5);
    float joint = max(smoothstep(.47, .5, f.x), smoothstep(.44, .5, f.y));
    c = vec3(.16, .155, .235) * (.8 + .4 * hash2(floor(b))) * (1. - .4 * joint);
    c = mix(c, vec3(.27, .25, .34), step(1.28, p.y));
    float ringA = atan(p.x, p.y);
    float vous = smoothstep(.46, .5, abs(fract(ringA / .2244) - .5));
    c = mix(c, vec3(.33, .29, .36) * (1. - .35 * vous), step(r, 1.17));
    c += vec3(1., .5, .16) * .3 * smoothstep(1.2, 1., r);
    c *= 1. - .3 * smoothstep(1.28, 1.2, p.y) * step(p.y, 1.28);
  } else {
    float d = hill - p.y;
    // rock ribs run down the slope, with snow lying between them
    float along = p.x * .9 + p.y * .55;
    float rib = outline(along * 1.6 + (ridge(p.y * 1.7) - .5) * .5) - outline(along * 1.6 + .09 + (ridge(p.y * 1.7) - .5) * .5);
    float lit = smoothstep(-.02, .02, rib);
    c = mix(vec3(.055, .062, .125), vec3(.105, .105, .185), lit);
    float cover = ridge(along * 2.3 + p.y * .8) + .5 * exp(-d * 1.5) - .22 * (1. - lit);
    float snow = smoothstep(.56, .585, cover);
    c = mix(c, mix(vec3(.25, .235, .39), vec3(.43, .36, .5), lit), snow);
    c += vec3(.85, .45, .3) * .16 * exp(-d * 7.);
  }
  return c;
}

void main(){
  float s = min(res.y, res.x * 1.45);
  vec2 uv = (gl_FragCoord.xy - .5 * res) / s - shift;
  vec3 ro = vec3(0., -.1, cz);
  vec3 rd = normalize(vec3(uv, F));
  float dist;
  vec3 c;
  if (cz > L) c = outside(uv / F, 1.);
  else if (cz < 0.) c = portal(ro, rd, dist);
  else c = inside(ro, rd, dist);

  // the light at the end of the tunnel
  float away = max(L - cz, .3);
  if (cz < L) {
    vec2 o = uv / F - vec2(0., .1 / away);
    float in_ = smoothstep(-1.5, 4., cz);
    c += vec3(.8, .92, 1.) * in_ * .55 * (1. / away) / (length(o) + 1. / away) * smoothstep(2., 9., away);
  }
  // the packet and its tail
  if (pkOn > 0. && cz < L) {
    for (int i = 0; i < 7; i++) {
      vec3 q = vec3(0., -.4, pk - float(i) * .22) - ro;
      float t = dot(q, rd);
      if (t > .1 && t < dist + 1.) {
        float d = length(q - rd * t);
        c += pkOn * vec3(.8, .93, 1.) * exp(-float(i) * .6) * .0011 / (d * d + .0009);
      }
    }
  }
  c += (hash2(gl_FragCoord.xy + fract(cz)) - .5) * .028;
  gl_FragColor = vec4(c, 1.);
}`;

export const LENGTH = 80;

export function createTunnel(canvas) {
  const gl = canvas.getContext('webgl', {
    antialias: false,
    alpha: false,
    powerPreference: 'low-power',
  });
  if (!gl) return null;

  const compile = (type, source) => {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      console.warn(gl.getShaderInfoLog(shader));
      return null;
    }
    return shader;
  };
  const vertex = compile(gl.VERTEX_SHADER, VERTEX);
  const fragment = compile(gl.FRAGMENT_SHADER, FRAGMENT);
  if (!vertex || !fragment) return null;
  const program = gl.createProgram();
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const a = gl.getAttribLocation(program, 'a');
  gl.enableVertexAttribArray(a);
  gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
  const at = (name) => gl.getUniformLocation(program, name);
  const u = { res: at('res'), shift: at('shift'), cz: at('cz'), pk: at('pk'), pkOn: at('pkOn') };

  return {
    resize(scale) {
      const width = Math.round(canvas.clientWidth * scale);
      const height = Math.round(canvas.clientHeight * scale);
      if (canvas.width === width && canvas.height === height) return;
      canvas.width = width;
      canvas.height = height;
      gl.viewport(0, 0, width, height);
    },
    draw({ z, x, y, packet, glow }) {
      gl.uniform2f(u.res, canvas.width, canvas.height);
      gl.uniform2f(u.shift, x, y);
      gl.uniform1f(u.cz, z);
      gl.uniform1f(u.pk, packet);
      gl.uniform1f(u.pkOn, glow);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    },
  };
}
