/**
 * Draws the films on the page. None of them exists. Each picture is a small program for the
 * graphics card, and each poster gets its lettering afterwards. Nothing is downloaded or traced.
 *
 *   node scripts/art.mjs                 draws everything again
 *   node scripts/art.mjs night-ferry     draws one title
 */
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { chromium } from 'playwright'

const root = resolve(import.meta.dirname, '..')
const out = join(root, 'src/art')
const font = readFileSync(join(root, 'src/fonts/archivo.woff2')).toString('base64')

/** Coordinates: y goes from 0 at the foot of the picture to 1 at the top, and x is 0 in the middle. */
const TOOLS = `#version 300 es
precision highp float;
uniform vec2 size, look;
uniform float zoom;
out vec4 ink;
float hash(vec2 p) { vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p); f = f * f * f * (f * (f * 6. - 15.) + 10.);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + 1.), f.x), f.y);
}
float fbm(vec2 p) { float s = 0., a = .5; for (int i = 0; i < 6; i++) { s += a * noise(p); p = mat2(1.6, 1.2, -1.2, 1.6) * p + 7.3; a *= .5; } return s; }
float ridge(float x, float rough, float seed) { return fbm(vec2(x * rough + seed, seed * 3.7)) - .5; }
float box(vec2 p, vec2 b) { vec2 d = abs(p) - b; return length(max(d, 0.)) + min(max(d.x, d.y), 0.); }
float cut(float d) { return smoothstep(.0016, -.0016, d); }
vec3 over(vec3 under, vec3 paint, float a) { return mix(under, paint, clamp(a, 0., 1.)); }
vec3 ramp(vec3 a, vec3 b, vec3 c, vec3 d, float t) { t = clamp(t, 0., 1.) * 3.; return t < 1. ? mix(a, b, t) : t < 2. ? mix(b, c, t - 1.) : mix(c, d, t - 2.); }
vec3 stars(vec2 p, float many) {
  vec3 s = vec3(0);
  for (int k = 0; k < 3; k++) {
    float f = 60. + float(k) * 70.; vec2 g = p * f, i = floor(g), c = fract(g) - .5 - (vec2(hash(i + 3.), hash(i + 9.)) - .5) * .6;
    float b = hash(i + float(k) * 31.);
    s += step(1. - many, b) * smoothstep(.22, 0., length(c)) * (.35 + .65 * hash(i + 5.)) * mix(vec3(1, .85, .7), vec3(.75, .87, 1), hash(i + 1.));
  }
  return s;
}
float disc(vec2 p, vec2 at, float r) { return cut(length(p - at) - r); }
float halo(vec2 p, vec2 at, float k) { return exp(-length(p - at) * k); }
`

const SCENES = {
  lighthouse: `
vec3 sky(vec2 p) {
  vec3 c = ramp(vec3(1.05, .42, .2), vec3(.62, .22, .24), vec3(.12, .13, .26), vec3(.02, .035, .09), (p.y - .34) / .62);
  float w = fbm(vec2(p.x * 1.5 + 3., p.y * 6.5) + fbm(p * 3.) * .8);
  c = mix(c, vec3(1.1, .48, .26) * (1.2 - p.y), smoothstep(.5, .78, w) * smoothstep(.95, .4, p.y) * .75);
  c = mix(c, vec3(.05, .05, .12), smoothstep(.55, .82, fbm(vec2(p.x * 1.1 - 4., p.y * 4.))) * .55);
  return c + stars(p, .035) * smoothstep(.62, 1., p.y) + vec3(1.2, .5, .18) * halo(p, vec2(-.52, .33), 3.4) * .5;
}
vec3 scene(vec2 p) {
  float h = .335; vec3 c;
  if (p.y > h) c = sky(p);
  else {
    float d = (h - p.y) / h, w = (noise(vec2(p.x * 16. / (.25 + d), 90. * pow(d, .45) * 2.)) - .5);
    c = sky(vec2(p.x + w * .1 * d, h + (h - p.y) * 1.25 + w * .09)) * mix(.75, .16, d);
    c += vec3(1.2, .5, .2) * smoothstep(.62, .95, noise(vec2(p.x * 30. / (.3 + d), 200. * pow(d, .5)))) * exp(-abs(p.x + .52) * 3.4) * .7 * (1. - d);
  }
  vec2 l = vec2(.3, .735);
  vec2 q = p - l; float a = .1;
  for (int s = -1; s < 2; s += 2) {
    vec2 b = mat2(cos(a), -sin(a), sin(a), cos(a)) * q; float r = b.x * float(s);
    if (r > 0.) c += vec3(1., .78, .46) * smoothstep(.012 + r * .13, 0., abs(b.y)) * exp(-r * 1.5) * (.55 + .5 * fbm(p * 7.)) * .95;
  }
  float land = .36 - pow(abs(p.x - .33), 1.5) * 1.05 + ridge(p.x, 7., 4.) * .07;
  float t = (l.y - .035 - p.y) / .4, half_ = mix(.021, .036, t);
  if (abs(q.x) < half_ + .002 && t > 0. && t < 1.1) {
    float side = q.x / half_, band = smoothstep(.46, .54, abs(fract(t * 3.2 + .1) - .5) * 2.);
    vec3 paint = mix(vec3(.62, .55, .5), vec3(.42, .09, .06), band) * mix(.95, .1, smoothstep(-.9, .75, side));
    paint += vec3(.9, .35, .12) * smoothstep(-.5, -1., side) * .5;
    c = over(c, paint, cut(abs(q.x) - half_));
  }
  c = over(c, vec3(.03, .025, .035), cut(box(q + vec2(0, .035), vec2(.032, .005))) );
  c = over(c, vec3(1.6, 1.25, .75), cut(box(q + vec2(0, .008), vec2(.016, .022))));
  c = over(c, vec3(.03, .025, .035), cut(max(abs(q.x) - (.05 - q.y) * .72, abs(q.y - .032) - .018)));
  c += vec3(1., .72, .38) * halo(p, l - vec2(0, .008), 15.) * .8;
  float rock = land - p.y;
  c = over(c, mix(vec3(.03, .022, .035), vec3(.2, .09, .07), smoothstep(.02, 0., rock) * smoothstep(.5, -.1, p.x)), cut(-rock));
  return c;
}`,
  ferry: `
vec4 ship(vec2 p) {
  vec2 q = p - vec2(-.02, .455); vec4 c = vec4(0);
  float bow = q.x < 0. ? .06 * smoothstep(-.3, -.42, q.x) : 0.;
  float hull = max(max(-.052 - q.y, q.y - .012 - bow), max(-q.x - .4 - (q.y) * .9, q.x - .35 - q.y * .25));
  vec3 dark = vec3(.018, .03, .045);
  c = mix(c, vec4(mix(dark, vec3(.24, .06, .035), smoothstep(-.03, -.036, q.y)), 1), cut(hull));
  for (int k = 0; k < 4; k++) {
    float f = float(k); vec2 b = q - vec2(-.02 + f * .02, .03 + f * .035); float w = .32 - f * .058;
    float d = box(b, vec2(w, .0165));
    c = mix(c, vec4(vec3(.05, .075, .1) + .02 * f, 1), cut(d));
    float n = 46.; vec2 g = vec2(b.x * n, b.y); float cell = floor(g.x), lit = step(.24, hash(vec2(cell, f)));
    float win = cut(box(vec2((fract(g.x) - .5) / n, g.y), vec2(.0066, .0068))) * step(abs(b.x), w - .014);
    c.rgb += win * mix(vec3(.12, .13, .15), vec3(1.7, 1.02, .46) * (.7 + .5 * hash(vec2(cell, f + 9.))), lit);
  }
  vec2 fu = q - vec2(.09, .185); c = mix(c, vec4(mix(vec3(.3, .08, .05), dark, step(.012, fu.y)), 1), cut(max(abs(fu.x + fu.y * .3) - .028, abs(fu.y) - .036)));
  c = mix(c, vec4(dark * 1.4, 1), cut(box(q - vec2(-.13, .2), vec2(.0022, .055))));
  c.rgb += vec3(1.5, .35, .2) * halo(q, vec2(-.13, .256), 90.) * 1.2; c.a = max(c.a, halo(q, vec2(-.13, .256), 90.));
  return c;
}
vec3 sky(vec2 p) {
  vec3 c = ramp(vec3(.17, .33, .36), vec3(.05, .16, .22), vec3(.014, .055, .1), vec3(.006, .014, .036), (p.y - .4) / .6);
  vec2 m = vec2(.47, .8);
  float w = fbm(vec2(p.x * 1.8 + 9., p.y * 5.) + fbm(p * 2.6) * .9);
  c += stars(p, .06) * smoothstep(.5, .85, p.y) * (1. - smoothstep(.45, .65, w));
  c += vec3(.55, .62, .55) * halo(p, m, 4.6) * .55;
  c = over(c, vec3(1.25, 1.12, .88) * (.82 + .28 * fbm(p * 26.)), disc(p, m, .043));
  return mix(c, vec3(.1, .2, .23) + vec3(.5, .5, .4) * halo(p, m, 5.), smoothstep(.48, .8, w) * .6);
}
vec3 scene(vec2 p) {
  float h = .405; vec3 c;
  if (p.y > h) { c = sky(p); vec4 s = ship(p); c = mix(c, s.rgb, s.a) + s.rgb * (1. - s.a) * .4; c += vec3(1., .55, .22) * exp(-length((p - vec2(-.02, .52)) * vec2(1., 2.4)) * 5.) * .22; }
  else {
    float d = (h - p.y) / h, w = noise(vec2(p.x * 13. / (.22 + d), 150. * pow(d, .5))) - .5, v = noise(vec2(p.x * 34. / (.3 + d) + 7., 260. * pow(d, .5))) - .5;
    vec2 r = vec2(p.x + (w * .06 + v * .025) * (.25 + d), h + (h - p.y) * .92 + w * .06);
    c = sky(r) * .55 * mix(1., .35, d); vec4 s = ship(r);
    c = mix(c, s.rgb * .62, s.a * .85); c += vec3(1., .55, .22) * exp(-abs(p.x + .02) * 3.2) * smoothstep(.1, .5, w + .3) * .16 * (1. - d);
    c += vec3(1., .92, .7) * smoothstep(.16, .42, v) * exp(-abs(p.x - .47) * (11. - d * 8.)) * (.9 - d * .5);
  }
  return c;
}`,
  dish: `
void dish(inout vec3 c, vec2 p, vec2 at, float s) {
  vec2 q = (p - at) / s; vec3 dark = vec3(.02, .012, .04);
  float leg = abs(abs(q.x) - (.02 + max(0., -q.y) * .26)) - .008;
  c = over(c, dark, cut(max(leg, max(q.y, -.62 - q.y)) * s));
  for (int k = 0; k < 4; k++) c = over(c, dark, cut(max(abs(fract(q.y * 6.5 + abs(q.x) * 4.) - .5) * .1 - .006, max(abs(q.x) - .02 + q.y * .26, max(q.y, -.62 - q.y))) * s));
  float a = .72; vec2 r = mat2(cos(a), -sin(a), sin(a), cos(a)) * (q - vec2(0, .1));
  float bowl = max(length(r * vec2(1, 1.35) - vec2(0, .42)) - .46, r.y + .02);
  float rim = length(vec2(r.x, (r.y + .02) * 4.2)) - .345;
  c = over(c, mix(vec3(.05, .03, .09), vec3(.44, .24, .4), smoothstep(.2, -.42, r.x + r.y)), cut(bowl * s));
  float ribs = smoothstep(.05, 0., abs(fract(atan((r.y + .02) * 4.2, r.x) * 2.6) - .5)) * .3 + smoothstep(.02, 0., abs(fract(length(vec2(r.x, (r.y + .02) * 4.2)) * 9.) - .5) * .1) * .2;
  c = over(c, mix(vec3(.72, .42, .55), vec3(.12, .07, .16), smoothstep(-.3, .32, r.x)) * (1. - ribs), cut(rim * s));
  c = over(c, dark, cut(max(abs(abs(r.x) - (.3 - r.y) * .5) - .006, max(-r.y, r.y - .3)) * s));
  c += vec3(1.8, .3, .2) * exp(-length(r - vec2(0, .31)) * 34.) * 1.2;
}
vec3 scene(vec2 p) {
  vec3 c = ramp(vec3(.86, .36, .42), vec3(.38, .16, .42), vec3(.1, .06, .24), vec3(.018, .016, .07), (p.y - .16) / .84);
  float band = p.y - .74 - p.x * .38, w = fbm(p * 4. + fbm(p * 7.));
  c += (vec3(.5, .34, .62) * smoothstep(.34, 0., abs(band)) * smoothstep(.3, .75, w) * .6 + stars(p, .05 + .1 * smoothstep(.3, 0., abs(band))) * 1.1) * smoothstep(.3, .62, p.y);
  c = mix(c, vec3(.75, .3, .42), smoothstep(.5, .8, fbm(vec2(p.x * 1.4, p.y * 8.))) * smoothstep(.6, .2, p.y) * .5);
  for (int k = 0; k < 3; k++) { float f = float(k); float y = .3 - f * .05 + ridge(p.x, 1.6 + f, 11. + f) * .2; c = over(c, mix(vec3(.42, .18, .36), vec3(.07, .035, .1), f / 2.) , cut(p.y - y)); }
  dish(c, p, vec2(.62, .34), .24); dish(c, p, vec2(.36, .36), .36); dish(c, p, vec2(-.06, .42), .66);
  float grass = .1 + ridge(p.x, 2., 5.) * .06 + noise(vec2(p.x * 150. + p.y * 30., 1.)) * .035;
  return over(c, vec3(.016, .01, .03), cut(p.y - grass));
}`,
  orchard: `
float tree(vec2 p, float seed) {
  vec2 q = p - vec2(0, .2); float n = (fbm(q * 14. + seed) - .5) * .16;
  float crown = min(length(q * vec2(.95, 1.15)) - .135, min(length(q - vec2(-.09, -.035)) - .085, length(q - vec2(.095, -.03)) - .08)) + n;
  float trunk = max(abs(p.x + sin(p.y * 20.) * .004) - .012 - max(0., .03 - p.y) * .2, max(-p.y, p.y - .16));
  return min(crown, trunk);
}
vec3 scene(vec2 p) {
  vec2 s = vec2(.26, .56);
  vec3 c = ramp(vec3(1.5, .92, .46), vec3(1.2, .66, .3), vec3(.84, .46, .27), vec3(.38, .25, .24), (p.y - .3) / .7);
  c = mix(c, vec3(1.5, .95, .55), smoothstep(.45, .8, fbm(vec2(p.x * 1.6 + 2., p.y * 7.))) * .5);
  c += vec3(1.3, .8, .38) * halo(p, s, 3.4) * .75; c = over(c, vec3(1.9, 1.6, 1.15), disc(p, s, .062));
  for (int k = 0; k < 6; k++) {
    float f = float(k), near = f / 5., y = .47 - f * .078 + ridge(p.x, .9 + f * .35, 20. + f * 3.) * .17;
    vec3 far = mix(vec3(1.16, .68, .33), vec3(.06, .03, .016), pow(near, .72));
    float scale = .32 + near * near * 1.25, step_ = .2 * scale, d = 1.;
    for (int j = -1; j < 2; j++) {
      float i = floor(p.x / step_) + float(j), x = (i + .5 + (hash(vec2(i, f)) - .5) * .35) * step_, base = .47 - f * .078 + ridge(x, .9 + f * .35, 20. + f * 3.) * .17;
      if (k > 0 && hash(vec2(i, f + 40.)) > .2) d = min(d, tree((p - vec2(x, base - .006)) / scale * 1.5, i + f * 9.) * scale / 1.5);
    }
    d = min(d, p.y - y);
    c = over(c, far + vec3(1., .5, .16) * smoothstep(.018, 0., -d) * exp(-abs(p.x - s.x) * 2.6) * (1. - near * .6) * .6, cut(d));
    c = mix(c, vec3(1.35, .8, .4), exp(-max(0., p.y - y + .1) * 13.) * step(p.y, y + .02) * (1. - near) * .34);
  }
  float ray = atan(p.x - s.x, s.y - p.y); c += vec3(1., .6, .25) * smoothstep(.48, .75, noise(vec2(ray * 9., 3.))) * smoothstep(.75, .05, length(p - s)) * step(p.y, s.y) * .16;
  return c;
}`,
  aurora: `
vec3 sky(vec2 p) {
  vec3 c = ramp(vec3(.11, .3, .36), vec3(.035, .12, .2), vec3(.012, .04, .1), vec3(.006, .012, .04), (p.y - .3) / .7);
  c += stars(p, .07) * smoothstep(.35, .7, p.y);
  for (int k = 0; k < 3; k++) {
    float f = float(k), x = p.x * (1.1 + f * .25) + f * 1.7, base = .52 + f * .07 + (fbm(vec2(x * 1.7, f * 5.)) - .5) * .52, up = p.y - base;
    float folds = .35 + .9 * pow(noise(vec2(x * 13. + fbm(vec2(x * 4., p.y * 2.)) * 3., f)), 1.6) + .35 * noise(vec2(x * 60., f + 3.));
    float a = smoothstep(-.02, .025, up) * exp(-max(up, 0.) * (5.2 - f)) * folds;
    c += mix(vec3(.18, 1.02, .6), vec3(.42, .3, .92), smoothstep(.02, .34, up)) * a * (.8 - f * .16);
  }
  return c;
}
vec3 scene(vec2 p) {
  vec3 c = sky(p);
  for (int k = 0; k < 4; k++) {
    float f = float(k), e = ridge(p.x, 1.9 + f * .6, 31. + f * 5.), y = .42 - f * .072 + e * (.44 - f * .08);
    float slope = fbm(vec2(p.x * 9. + p.y * 5., p.y * 11. + f * 9.)), snow = smoothstep(.4, .56, slope + (p.y - y) * .8 + .08);
    vec3 paint = mix(vec3(.022, .05, .08), vec3(.2, .4, .46), snow) * mix(1.1, .42, f / 3.) + vec3(.04, .2, .14) * snow;
    c = over(c, mix(paint, vec3(.1, .27, .32), .3 - f * .09), cut(p.y - y));
  }
  for (int k = 0; k < 2; k++) for (int j = -1; j < 2; j++) {
    float f = float(k), wide = .052 + f * .05, i = floor(p.x / wide) + float(j), x = (i + .5 + (hash(vec2(i, f + 2.)) - .5) * .7) * wide;
    float tall = (.12 + .1 * hash(vec2(i, f + 7.))) * (1. + f * .9) * (.55 + .45 * smoothstep(.1, .5, abs(p.x + .1)));
    float base = .02 - f * .1, t = (base + tall - p.y) / tall;
    if (t > 0. && t < 1.) c = over(c, mix(vec3(.02, .06, .08), vec3(.004, .014, .022), f), cut(abs(p.x - x) - t * tall * .2 * (.55 + .45 * fract(t * 8.))));
  }
  vec2 m = p - vec2(.31, .2); float tall = .5;
  float w = .014 * (1. - m.y / tall) + .003;
  if (m.y > 0. && m.y < tall) c = over(c, vec3(.006, .014, .022), cut(min(abs(abs(m.x) - w) - .0014, abs(fract(m.y * 26. + m.x / w * .5) - .5) / 26. - .0012 + step(w, abs(m.x)))));
  c = over(c, vec3(.006, .014, .022), min(1., cut(abs(abs(m.x) - (tall - m.y) * .3) - .0007) * step(0., m.y) * step(m.y, tall)));
  for (int k = 0; k < 3; k++) c += vec3(1.9, .22, .14) * halo(m, vec2(0, tall - float(k) * .17), 42.) * 1.1;
  return c;
}`,
  train: `
vec3 scene(vec2 p) {
  vec3 c = ramp(vec3(.86, .66, .56), vec3(.42, .46, .56), vec3(.14, .24, .38), vec3(.04, .085, .17), (p.y - .34) / .66);
  c = mix(c, vec3(.95, .68, .56), smoothstep(.46, .78, fbm(vec2(p.x * 1.3 + 5., p.y * 8.))) * smoothstep(.95, .5, p.y) * .6);
  c += stars(p, .03) * smoothstep(.75, 1., p.y); c = over(c, vec3(1.2, 1.1, .98), disc(p, vec2(-.36, .82), .026)); c += vec3(.5, .45, .42) * halo(p, vec2(-.36, .82), 8.) * .5;
  for (int k = 0; k < 4; k++) {
    float f = float(k), y = .62 - f * .085 + ridge(p.x, 1.3 + f * .5, 51. + f * 4.) * (.46 - f * .06);
    vec3 paint = mix(vec3(.42, .46, .56), vec3(.045, .075, .11), f / 3.);
    c = over(c, mix(paint, vec3(.68, .6, .6), smoothstep(y, y - .34, p.y) * (.75 - f * .16)), cut(p.y - y));
  }
  float deck = .43 + p.x * .035, u = p.y - deck, arch = .17, cell = (fract(p.x / arch + .5) - .5) * arch;
  float hole = max(abs(cell) - arch * .37, u + .075); hole = min(hole, length(vec2(cell, u + .075)) - arch * .37);
  float stone = max(u, -hole); stone = max(stone, -(p.y + .1));
  vec3 brick = mix(vec3(.12, .14, .18), vec3(.045, .06, .09), smoothstep(-.02, .04, abs(cell) - arch * .37)) * (.8 + .4 * fbm(p * vec2(30., 60.)));
  c = over(c, mix(brick, vec3(.6, .55, .58), smoothstep(.36, -.1, p.y) * .92), cut(stone));
  float tx = p.x + .62; vec2 q = vec2(p.x, u - .034);
  if (p.x < .47) {
    float len = .262, car = fract((p.x - .47) / len), gap = min(car, 1. - car) * len;
    float nose = smoothstep(.47, .4, p.x) * .028;
    float body = max(abs(q.y) - (.0275 - step(.4, p.x) * (.028 - nose) * .6), .0025 - gap);
    c = over(c, mix(vec3(.035, .07, .12), vec3(.55, .16, .08), smoothstep(.003, 0., abs(q.y + .012) - .003)), cut(body));
    float n = 12.; vec2 g = vec2((fract(car * n) - .5) * len / n, q.y - .007);
    float win = cut(box(g, vec2(.0066, .0085)) ) * step(.05, car) * step(car, .95); float lit = step(.2, hash(vec2(floor(car * n), floor((p.x - .47) / len))));
    c = over(c, mix(vec3(.08, .1, .14), vec3(1.7, 1.12, .55), lit), win);
  }
  c += vec3(1.7, 1.2, .62) * halo(p, vec2(.472, deck + .024), 26.) * 1.1; if (p.x > .47) c += vec3(1., .75, .42) * smoothstep(.02 + (p.x - .47) * .3, 0., abs(u - .02 + (p.x - .47) * .05)) * exp(-(p.x - .47) * 5.) * .5;
  c += vec3(1., .6, .25) * exp(-abs(u - .03) * 24.) * .16 * step(p.x, .47);
  float mist = fbm(vec2(p.x * 1.6 + 1., p.y * 4.6) + fbm(p * 3.) * .7);
  c = mix(c, vec3(.74, .67, .68), smoothstep(.42, .02, p.y) * smoothstep(.2, .62, mist + (.2 - p.y) * .9) * .96);
  float t = .02 + ridge(p.x, 3., 70.) * .12 + .13 * pow(abs(p.x), 1.4);
  for (int j = -1; j < 2; j++) { float wide = .06, i = floor(p.x / wide) + float(j), x = (i + .5 + (hash(vec2(i, 2.)) - .5) * .8) * wide, tall = .1 + .11 * hash(vec2(i, 5.)), b = .02 + .13 * pow(abs(x), 1.4), q2 = (b + tall - p.y) / tall; if (q2 > 0.) c = over(c, vec3(.02, .035, .055), cut(abs(p.x - x) - q2 * tall * .2 * (.55 + .45 * fract(q2 * 7.)))); }
  return over(c, vec3(.02, .035, .055), cut(p.y - t));
}`,
  copper: `
vec3 scene(vec2 p) {
  vec2 s = vec2(.08, .5);
  vec3 c = ramp(vec3(1.3, .56, .2), vec3(1.05, .36, .12), vec3(.52, .15, .08), vec3(.15, .05, .05), (p.y - .28) / .72);
  float w = fbm(p * vec2(2.2, 3.4) + fbm(p * 3.4 + 2.) * 1.5), v = fbm(p * vec2(3., 7.) + w * 2.);
  c = over(c, mix(vec3(1.75, 1.12, .6), vec3(1.5, .62, .24), smoothstep(.68, .32, p.y)), disc(p, s, .235)); c += vec3(1.2, .5, .16) * exp(-max(0., length(p - s) - .235) * 6.) * .4;
  c = mix(c, vec3(.3, .08, .05), smoothstep(.45, .78, w) * smoothstep(.42, .95, p.y) * .92); c = mix(c, vec3(1.15, .45, .18), smoothstep(.55, .75, v) * smoothstep(.25, .5, p.y) * .3);
  for (int k = 0; k < 3; k++) {
    float f = float(k), x = p.x * (1. + f * .3) + f * 3.1, m = smoothstep(.5, .54, noise(vec2(x * 2.1, f * 7. + 3.))) * .13 + smoothstep(.6, .63, noise(vec2(x * 3.3 + 8., f))) * .06;
    float y = .3 - f * .05 + m * (1. - f * .28) + ridge(p.x, 5., f) * .02;
    c = over(c, mix(vec3(.72, .22, .1), vec3(.17, .045, .032), f / 2.) + vec3(.3, .1, .03) * smoothstep(.0, -.1, p.y - y) * (1. - f * .4), cut(p.y - y));
  }
  float ground = .185; vec3 earth = mix(vec3(.13, .035, .025), vec3(.03, .01, .01), (ground - p.y) / ground);
  float road = abs(p.x - .08 - (ground - p.y) * .12) - (ground - p.y) * .7 - .004;
  earth = mix(earth, vec3(.075, .03, .028), cut(road)); earth += vec3(1.2, .5, .2) * cut(abs(p.x - .08 - (ground - p.y) * .12) - (ground - p.y) * .016) * step(.5, fract(1.1 / (ground + .02 - p.y))) * .3;
  c = over(c, earth + vec3(.8, .28, .08) * exp(-abs(p.x - .08) * 5.) * exp(-(ground - p.y) * 18.) * .5, cut(p.y - ground - ridge(p.x, 6., 2.) * .01));
  for (int k = 0; k < 9; k++) { float f = float(k), z = pow(.68, f), x = .11 + z * .72, top = ground + z * .5, wide = .006 * z + .0008; c = over(c, vec3(.03, .01, .01), max(cut(box(p - vec2(x, (top + ground - z * .16) * .5), vec2(wide, (top - ground + z * .16) * .5))), cut(box(p - vec2(x, top - z * .05), vec2(z * .075, .004 * z + .0006))))); }
  vec2 car = p - vec2(.083, ground - .012); c = over(c, vec3(.03, .01, .01), max(cut(box(car, vec2(.014, .006))), cut(box(car - vec2(0, .008), vec2(.009, .006)))));
  c += vec3(1.8, 1.4, .9) * (halo(car, vec2(-.009, 0), 90.) + halo(car, vec2(.009, 0), 90.)) * 1.1;
  return c;
}`,
  corridor: `
vec3 scene(vec2 p) {
  vec3 o = vec3(0, 0, 0), d = normalize(vec3(p.x - .06, p.y - .5, .78)); float w = .62, hi = .72, lo = -.62;
  float tx = (d.x > 0. ? w : -w) / d.x, ty = (d.y > 0. ? hi : lo) / d.y, t = min(tx, ty), far = 8.2; bool end = t * d.z > far; if (end) t = far / d.z;
  vec3 q = d * t; vec3 paint; float gloss = 0.;
  if (end) paint = vec3(.12, .2, .17);
  else if (tx < ty) {
    float z = q.z, up = (q.y - lo) / (hi - lo);
    paint = mix(vec3(.13, .055, .035), vec3(.1, .19, .155), smoothstep(.355, .36, up)); paint = mix(paint, vec3(.5, .33, .14) * .6, smoothstep(.012, .008, abs(up - .36)));
    paint *= .85 + .15 * step(.5, fract(z * 9.)) * step(.36, up);
    float cell = fract(z / 1.7 + .32), door = max(abs(cell - .5) * 1.7 - .3, up - .73), frame = max(abs(cell - .5) * 1.7 - .345, up - .76);
    paint = mix(paint, vec3(.055, .025, .018), step(frame, 0.)); paint = mix(paint, vec3(.17, .07, .035) * (1. - .35 * step(.0, -max(abs(cell - .5) * 1.7 - .2, abs(fract(up * 2.75) - .5) - .36))), step(door, 0.));
    paint += vec3(1., .7, .3) * smoothstep(.03, .0, length(vec2((cell - .5) * 1.7 - .23, (up - .34) * 1.34))) * .5;
  } else if (d.y < 0.) {
    float run = abs(q.x); vec2 g = vec2(q.x * 7., q.z * 3.2); float pat = step(.42, abs(fract(g.x + step(.5, fract(g.y)) * .5) - .5) + abs(fract(g.y * 2.) - .5) * .5);
    paint = run < .4 ? mix(vec3(.32, .035, .03), vec3(.44, .11, .04), pat) : vec3(.09, .04, .02); if (abs(run - .385) < .012) paint = vec3(.5, .32, .1);
  } else paint = vec3(.13, .12, .09);
  vec3 light = vec3(.012, .016, .02);
  for (int k = 0; k < 5; k++) { vec3 l = vec3(0, .6, .75 + float(k) * 1.7) - q; float r2 = dot(l, l); light += vec3(1., .62, .27) * .16 / (r2 + .05) * (k == 1 ? .25 : 1.); }
  float lz = q.z - 3.05; float spill = exp(-lz * lz * 3.4) * (q.x < -.55 ? .3 : smoothstep(.75, -.6, q.x)); light += vec3(1.5, .92, .4) * spill * 1.5;
  vec3 c = paint * light * 2.1;
  if (!end && tx < ty && d.x < 0. && abs(q.z - 3.04) < .27 && (q.y - lo) / (hi - lo) < .73) c = vec3(2., 1.36, .68) * (.75 + .3 * q.y);
  for (int k = 0; k < 5; k++) { vec3 l = vec3(0, .62, .75 + float(k) * 1.7); vec2 s = l.xy / l.z * .78 + vec2(.06, .5); float r = .055 / l.z; c = over(c, vec3(1.9, 1.35, .75) * (k == 1 ? .3 : 1.), cut(length((p - s) * vec2(1, 1.9)) - r)); c += vec3(1., .6, .25) * exp(-length(p - s) * 9. * l.z * .6) * (k == 1 ? .03 : .16); }
  vec3 m = vec3(-.1, lo, 4.3); vec2 f = m.xy / m.z * .78 + vec2(.06, .5); float s = .78 / m.z; vec2 h = (p - f) / s;
  float who = min(length((h - vec2(0, .86)) * vec2(1.15, 1)) - .075, max(abs(h.x) - mix(.09, .15, smoothstep(.78, .4, h.y)) , max(-h.y, h.y - .78)));
  c = over(c, vec3(.012, .01, .012), smoothstep(.01, -.01, who)); c += vec3(1.2, .7, .3) * smoothstep(.03, 0., abs(who + .012)) * step(h.x, 0.) * .22 * step(who, 0.);
  return c;
}`,
  orbit: `
vec3 scene(vec2 p) {
  vec2 o = vec2(.16, -1.02); float R = 1.42, r = length(p - o), a = r - R; vec2 n = (p - o) / r, s = vec2(-.33, .345);
  vec3 c = vec3(.003, .005, .014) + stars(p, .1) * 1.1; float w = fbm(p * 3. + 4.); c += vec3(.05, .06, .16) * smoothstep(.4, .8, w) * .5;
  float sun = exp(-length(p - s) * 2.6);
  if (a < 0.) {
    float z = sqrt(max(0., 1. - r * r / (R * R))); vec2 g = p * 2.4 / (.35 + z);
    float land = smoothstep(.5, .58, fbm(g * 1.7 + 8.)), cl = smoothstep(.46, .76, fbm(g * 2.6 + fbm(g * 3.) * 1.2));
    vec3 day = mix(vec3(.015, .07, .17), vec3(.09, .11, .08), land); day = mix(day, vec3(.62, .68, .76), cl * .85);
    float lit = smoothstep(.9, .05, length(p - s)) ; c = day * (lit * 1.25 + .035) + vec3(1.2, .55, .22) * exp(-length(p - s) * 7.) * (.25 + cl * .7);
    vec2 t = p * 60.; c += vec3(1.3, .75, .32) * step(.965, hash(floor(t))) * smoothstep(.4, .1, length(fract(t) - .5)) * land * smoothstep(.45, .85, length(p - s)) * smoothstep(.45, .6, fbm(p * 11.)) * 1.3;
    c = mix(c, vec3(.2, .46, .95) * (sun * 1.5 + .1), exp(a * 26.) * .8);
  } else c += (mix(vec3(.24, .52, 1.1), vec3(1.4, .68, .32), smoothstep(.7, .0, length(p - s))) * exp(-a * 42.) + vec3(.1, .22, .6) * exp(-a * 13.) * .5) * (sun * 1.6 + .1);
  c += vec3(1.8, 1.4, 1.) * exp(-length(p - s) * 22.) * 1.6 + vec3(1.1, .6, .3) * exp(-length((p - s) * vec2(1., 5.)) * 5.) * .45 * smoothstep(-.02, .02, a);
  float A = -.32; vec2 q = mat2(cos(A), -sin(A), sin(A), cos(A)) * (p - vec2(.36, .72)); vec3 dark = vec3(.02, .024, .04), rim = vec3(1., .62, .38);
  float bd = min(box(q, vec2(.15, .013)) , min(box(q, vec2(.014, .085)), box(q - vec2(-.07, 0), vec2(.03, .021))));
  bd = min(bd, min(box(q - vec2(.065, 0), vec2(.026, .019)), box(q, vec2(.235, .003))));
  c = over(c, dark + rim * smoothstep(-.001, -.012, q.y + abs(q.x) * .01) * .55, cut(bd));
  for (int k = -1; k < 2; k += 2) for (int j = -1; j < 2; j += 2) { vec2 v = q - vec2(float(k) * .2, float(j) * .074); float b = box(v, vec2(.026, .062)); vec3 cells = mix(vec3(.05, .07, .17), vec3(.9, .5, .24), smoothstep(.12, -.2, v.x + v.y + float(k) * .06)) * (.72 + .28 * step(.12, fract(v.y * 80.)) * step(.12, fract(v.x * 58.))); c = over(c, cells, cut(b)); }
  for (int k = 0; k < 5; k++) c += vec3(1.6, 1.1, .6) * exp(-length(q - vec2(-.085 + float(k) * .012, .004)) * 420.) * 1.4;
  return c;
}`,
  lanterns: `
vec3 sky(vec2 p) {
  vec3 c = ramp(vec3(.66, .25, .24), vec3(.27, .13, .32), vec3(.07, .06, .2), vec3(.018, .02, .075), (p.y - .3) / .7);
  c = mix(c, vec3(.6, .22, .28), smoothstep(.5, .8, fbm(vec2(p.x * 1.4 + 6., p.y * 7.))) * .4 * smoothstep(.9, .4, p.y)); c += stars(p, .05) * smoothstep(.55, 1., p.y);
  for (int k = 0; k < 2; k++) { float f = float(k), y = .385 - f * .035 + ridge(p.x, 1.5 + f, 81. + f) * .24; c = over(c, mix(vec3(.24, .1, .24), vec3(.06, .035, .1), f), cut(p.y - y)); }
  for (int k = 0; k < 44; k++) {
    float f = float(k), z = pow(hash(vec2(f, 4.)), 2.2); vec2 at = vec2((hash(vec2(f, 1.)) - .5) * 2.1, .37 + hash(vec2(f, 2.)) * .6 * (1.1 - z * .25)); float s = .008 + z * .044;
    vec2 q = (p - at) / s; float m = q.y * .5 + .5, wide = .62 + .2 * sin(clamp(m, 0., 1.) * 2.6); float d = max(abs(q.x) - wide, abs(q.y) - 1.);
    float g = mix(1.5, .5, clamp(m, 0., 1.)) * (1. - .35 * q.x * q.x);
    c += vec3(1., .42, .12) * exp(-length(p - at) / s * .62) * .5; c = over(c, vec3(1.7, .78, .26) * g + vec3(.6, .45, .2) * exp(-length(q + vec2(0, .8)) * 3.), smoothstep(.06, -.06, d));
  }
  return c;
}
vec3 scene(vec2 p) {
  float h = .33; vec3 c;
  if (p.y > h) c = sky(p);
  else {
    float d = (h - p.y) / h, w = noise(vec2(p.x * 12. / (.25 + d), 130. * pow(d, .5))) - .5, v = noise(vec2(p.x * 26. / (.3 + d), 240. * pow(d, .5))) - .5;
    c = sky(vec2(p.x + w * .05 * (.3 + d), h + (h - p.y) * 1.3 + w * .11 + v * .05)) * mix(.72, .3, d);
    c += vec3(1., .42, .14) * smoothstep(.24, .44, v) * .3 * (1. - d);
  }
  vec2 b = p - vec2(-.13, .235); float hull = max(max(-b.y - .028 + b.x * b.x * .9, b.y - .004 - b.x * b.x * 1.2), abs(b.x) - .19);
  c = over(c, vec3(.022, .014, .03), cut(hull));
  for (int k = 0; k < 4; k++) { float f = float(k); vec2 q = b - vec2(-.1 + f * .062, .034 + .008 * hash(vec2(f, 3.))); c = over(c, vec3(.022, .014, .03), cut(min(length(q - vec2(0, .02)) - .0125, max(abs(q.x) - .015 + q.y * .1, abs(q.y + .015) - .026)))); }
  vec2 l = b - vec2(.15, .06); c = over(c, vec3(1.9, .95, .34), cut(box(l, vec2(.009, .013)))); c += vec3(1., .45, .14) * exp(-length(l) * 15.) * .8;
  return c;
}`,
  city: `
vec3 scene(vec2 p) {
  vec3 c = ramp(vec3(.95, .34, .3), vec3(.46, .15, .33), vec3(.13, .075, .23), vec3(.025, .024, .075), (p.y - .3) / .7);
  c = mix(c, vec3(.98, .4, .3), smoothstep(.5, .78, fbm(vec2(p.x * 1.7, p.y * 6.))) * .4 * smoothstep(.95, .45, p.y));
  for (int k = 0; k < 5; k++) {
    float f = float(k), wide = .062 + f * .03, u = p.x + f * .37 + 5., i = floor(u / wide), x = fract(u / wide), top = .74 - f * .075 - .1 * abs(p.x) - hash(vec2(i, f)) * (.3 - f * .02) + step(.8, hash(vec2(i, f + 3.))) * .13;
    vec3 wall = mix(vec3(.36, .14, .27), vec3(.02, .014, .035), pow(f / 4., .6)); if (p.y < top) {
      c = wall * (.88 + .16 * x); float n = 4. + floor(f * .8), lines = 34. - f * 3.6; vec2 g = vec2(x * n, (top - p.y) * lines); vec2 e = fract(g) - .5; float r = hash(floor(g) + i * 7. + f * 31.);
      float win = step(abs(e.x), .27) * step(abs(e.y), .24) * step(1., g.y) * step(.6 - f * .02, r); c += win * mix(vec3(1.5, .82, .34), vec3(.62, .85, 1.2), step(.94, r)) * (.35 + .75 * hash(floor(g) + 3.)) * (.35 + f * .17);
    }
    c = mix(c, vec3(.66, .24, .29), .2 * (1. - f / 4.) * smoothstep(.7, .2, p.y));
  }
  float street = .17; if (p.y < street) {
    float d = (street - p.y) / street; c = vec3(.022, .015, .036); for (int k = 0; k < 16; k++) { float f = float(k), x = (hash(vec2(f, 1.)) - .5) * 1.9; vec3 hue = f < 7. ? vec3(1.5, .72, .26) : f < 11. ? vec3(1.4, .2, .16) : vec3(.35, .7, 1.1); c += hue * exp(-abs(p.x - x + (noise(vec2(p.y * 90., f)) - .5) * .035) * 60.) * (.28 + .3 * noise(vec2(p.x * 30., p.y * 160.))) * exp(-d * 1.6); }
  }
  vec2 b = p - vec2(.03, .098); vec3 k0 = vec3(.006, .004, .012); float wheel = min(abs(length(b - vec2(-.062, 0)) - .034), abs(length(b - vec2(.062, 0)) - .034)) - .0026;
  float frame = min(min(box(mat2(.87, -.5, .5, .87) * (b - vec2(-.02, .022)), vec2(.05, .0022)), box(mat2(.5, .87, -.87, .5) * (b - vec2(.045, .028)), vec2(.036, .0022))), box(b - vec2(-.005, .047), vec2(.04, .0022)));
  float man = min(length(b - vec2(.022, .148)) - .0145, box(mat2(.8, .6, -.6, .8) * (b - vec2(-.003, .1)), vec2(.036, .0135)) - .004); man = min(man, box(b - vec2(-.045, .113), vec2(.021, .021)) - .003); man = min(man, box(mat2(.42, .9, -.9, .42) * (b - vec2(-.008, .037)), vec2(.04, .0055)));
  c = over(c, k0, cut(min(min(wheel, frame), man))); c += vec3(1.6, 1.1, .6) * exp(-length(b - vec2(.092, .05)) * 42.) + vec3(1.5, .15, .1) * exp(-length(b - vec2(-.098, .035)) * 70.);
  return c;
}`,
  meadow: `
vec3 scene(vec2 p) {
  vec2 s = vec2(-.3, .66);
  vec3 c = ramp(vec3(1.05, .92, .72), vec3(.82, .88, .8), vec3(.46, .68, .72), vec3(.2, .42, .54), (p.y - .3) / .7); c = mix(c, vec3(1.12, 1., .84), smoothstep(.48, .8, fbm(vec2(p.x * 1.8, p.y * 5.) + fbm(p * 4.) * .6)) * .7);
  c += vec3(.6, .5, .32) * halo(p, s, 3.6) * .6; c = over(c, vec3(1.35, 1.25, 1.05), disc(p, s, .05));
  for (int k = 0; k < 5; k++) { float f = float(k), y = .5 - f * .082 + ridge(p.x, 1. + f * .5, 91. + f * 2.) * .22; vec3 paint = mix(vec3(.56, .74, .68), vec3(.035, .13, .085), pow(f / 4., .8)); c = over(c, mix(paint, vec3(1., .92, .72), smoothstep(y - .14, y, p.y) * (.34 - f * .06)), cut(p.y - y)); }
  vec2 t = p - vec2(.33, .235); float crown = length((t - vec2(0, .3)) * vec2(.85, 1)) - .15 + (fbm(t * 13.) - .5) * .13, trunk = max(abs(t.x + sin(t.y * 14.) * .006) - .009 - max(0., .05 - t.y) * .2, max(-t.y - .06, t.y - .25));
  c = over(c, mix(vec3(.05, .15, .095), vec3(.4, .5, .24), smoothstep(.1, -.16, t.x - t.y * .4 + .2) * smoothstep(-.09, 0., crown)), cut(min(crown, trunk)));
  vec2 b = p - vec2(-.06, .2); vec3 tin = mix(vec3(.62, .5, .3), vec3(.08, .1, .09), smoothstep(-.03, .035, b.x)); float bot = min(box(b - vec2(0, .055), vec2(.026, .034)) - .006, box(b - vec2(0, .122), vec2(.019, .015)) - .007); bot = min(bot, min(box(b - vec2(-.013, .002), vec2(.0045, .025)), box(b - vec2(.013, .002), vec2(.0045, .025)))); bot = min(bot, min(box(b - vec2(0, .152), vec2(.0014, .014)), box(b - vec2(.036, .052), vec2(.004, .027))));
  c = over(c, tin, cut(bot)); c = over(c, vec3(1.6, 1.2, .5), max(cut(length(b - vec2(-.009, .124)) - .0042), cut(length(b - vec2(.009, .124)) - .0042)));
  for (int k = 0; k < 3; k++) { vec2 h = p - vec2(.1 + float(k) * .082, .165 - float(k) * .012); vec3 wood = mix(vec3(.95, .85, .62), vec3(.3, .32, .24), smoothstep(-.02, .025, h.x)); c = over(c, wood * (.72 + .28 * step(.16, fract(h.y * 46.))), cut(box(h - vec2(0, .028), vec2(.022, .036)))); c = over(c, vec3(.2, .24, .19), cut(box(h - vec2(0, .067), vec2(.027, .004)))); }
  float g = .115 + ridge(p.x, 2.4, 8.) * .07 + noise(vec2(p.x * 120. + p.y * 40., 2.)) * .045; c = over(c, vec3(.022, .085, .055), cut(p.y - g));
  for (int k = 0; k < 60; k++) { float f = float(k); vec2 at = vec2((hash(vec2(f, 1.)) - .5) * 2., hash(vec2(f, 2.)) * .16); c = over(c, mix(vec3(1.15, .85, .4), vec3(1.05, .98, .88), hash(vec2(f, 6.))), cut(length(p - at) - .0022 - .0032 * hash(vec2(f, 3.)))); }
  return c;
}`,
  island: `
vec3 sky(vec2 p) { vec3 c = ramp(vec3(.98, .82, .64), vec3(.6, .7, .68), vec3(.24, .46, .53), vec3(.08, .23, .32), (p.y - .4) / .6); c = mix(c, vec3(1.1, .93, .75), smoothstep(.46, .78, fbm(vec2(p.x * 1.5 + 2., p.y * 7.) + fbm(p * 3.) * .5)) * .6); vec2 s = vec2(-.2, .5); return over(c + vec3(.7, .5, .28) * halo(p, s, 4.) * .6, vec3(1.5, 1.32, 1.02), disc(p, s, .036)); }
vec3 scene(vec2 p) {
  float h = .4; vec3 c;
  if (p.y > h) c = sky(p); else { float d = (h - p.y) / h, w = noise(vec2(p.x * 12. / (.22 + d), 150. * pow(d, .5))) - .5, v = noise(vec2(p.x * 30. / (.3 + d), 260. * pow(d, .5))) - .5; c = sky(vec2(p.x + w * .08, h + (h - p.y) * 1.2 + w * .08)) * mix(vec3(.72, .8, .82), vec3(.1, .24, .3), d); c += vec3(1.2, .95, .6) * smoothstep(.14, .42, v) * exp(-abs(p.x + .2) * (8. - d * 5.)) * .9; }
  float y = .43 + .17 * exp(-pow((p.x - .36) * 3.6, 2.)) + .06 * exp(-pow((p.x - .16) * 7., 2.)) + ridge(p.x, 6., 3.) * .05 - .07 * smoothstep(.2, .6, abs(p.x - .3)) ; float isle = max(p.y - y, h - .006 - p.y); isle = max(isle, abs(p.x - .32) - .36 + max(0., p.y - h) * .9 + ridge(p.y, 22., 6.) * .03); c = over(c, mix(vec3(.1, .19, .2), vec3(.035, .085, .1), smoothstep(.1, .5, p.x)), cut(isle));
  for (int k = 0; k < 4; k++) { float f = float(k), x = .06 + f * .145, top = .57 + .05 * sin(f * 2.) + step(1.5, f) * step(f, 2.5) * .1; c = over(c, vec3(.025, .06, .075), max(cut(box(p - vec2(x, top - .08), vec2(.0022, .1))), cut(box(p - vec2(x, top), vec2(.017, .0018))))); if (k < 3) { float x2 = x + .145, t2 = .57 + .05 * sin((f + 1.) * 2.) + step(1.5, f + 1.) * step(f + 1., 2.5) * .1, u = (p.x - x) / .145; if (u > 0. && u < 1.) c = over(c, vec3(.025, .06, .075), cut(abs(p.y - mix(top, t2, u) + .05 * u * (1. - u) * 4. * .6) - .0005) * .9); } }
  vec2 o = p - vec2(.27, .5); c = over(c, vec3(.03, .06, .075), max(cut(box(o, vec2(.028, .018))), cut(max(abs(o.x) - .034 + (o.y - .018) * 1.4, abs(o.y - .028) - .012)))); c = over(c, vec3(1.7, 1.1, .5), max(cut(box(o - vec2(-.012, 0), vec2(.005, .006))), cut(box(o - vec2(.011, 0), vec2(.005, .006)))));
  return c;
}`,
  pier: `
float bulbs(vec2 p) { return exp(-length(vec2((fract(p.x * 9.) - .5) / 9., p.y - .845 + .028 * sin(fract(p.x * 1.8) * 3.14159))) * 120.); }
vec3 above(vec2 p) {
  vec3 c = ramp(vec3(.12, .25, .29), vec3(.045, .13, .18), vec3(.016, .055, .095), vec3(.008, .02, .045), (p.y - .34) / .66); float fog = fbm(vec2(p.x * 1.3 + 2., p.y * 3.6) + fbm(p * 2.4) * .8);
  c = mix(c, vec3(.13, .25, .28), smoothstep(.35, .8, fog) * .55);
  vec2 q = p - vec2(.47, .43); vec3 hull = vec3(.02, .035, .05);
  c = over(c, hull, cut(max(max(-q.x - .36 + q.y * .55, -.12 - q.y), q.y - .045))); c = over(c, vec3(.2, .05, .035), cut(max(max(-q.x - .36 + q.y * .55, -.12 - q.y), q.y + .062)));
  for (int k = 0; k < 5; k++) { float f = float(k); vec2 b = q - vec2(.12 + f * .055, .075 + f * .06); float w = .42 - f * .012; c = over(c, vec3(.06, .085, .105) + f * .008, cut(box(b, vec2(w, .029)))); float n = 21.; float cell = floor(b.x * n), r = hash(vec2(cell, f + 5.)); float win = cut(box(vec2((fract(b.x * n) - .5) / n, b.y), vec2(.0145, .0115)) - .002) * step(abs(b.x), w - .02); c = over(c, r > .22 ? vec3(1.6, .98, .46) * (.65 + .5 * r) : vec3(.05, .07, .09), win); c += vec3(1., .55, .22) * exp(-abs(b.y) * 40.) * step(abs(b.x), w) * .1; }
  c = mix(c, vec3(.16, .27, .29), smoothstep(.5, .85, fog) * .42);
  c += vec3(1., .58, .25) * exp(-length((p - vec2(.6, .56)) * vec2(1., 1.6)) * 3.2) * .26;
  for (int k = -1; k < 2; k += 2) c = over(c, vec3(.018, .024, .032), cut(box(p - vec2(-.42 + float(k) * .225, .5), vec2(.0065, .26))));
  vec2 s = p - vec2(-.42, .665); c += vec3(.9, .5, .2) * exp(-max(0., box(s, vec2(.25, .088))) * 8.) * .5; c = over(c, vec3(.02, .022, .028), cut(box(s, vec2(.268, .104)) - .006)); c = over(c, vec3(1.5, 1.18, .74) * (.88 + .16 * noise(p * 5.)) * (1. - .24 * length(s * vec2(2.6, 5.))), cut(box(s, vec2(.253, .09)) - .003));
  c += vec3(1.5, .85, .36) * bulbs(p) * .9; return c;
}
vec3 scene(vec2 p) {
  float h = .235; vec3 c;
  if (p.y > h) c = above(p); else {
    float d = (h - p.y) / h; vec2 g = vec2(p.x / (.35 + d), 1. / (d + .12)); float plank = fract(g.y * 2.4), n = fbm(vec2(p.x * 5. / (.35 + d), g.y * 3.)), wet = smoothstep(.34, .62, n);
    vec3 deck = vec3(.04, .046, .052) * (.5 + .7 * noise(vec2(g.x * 3., floor(g.y * 2.4)))) * smoothstep(0., .09, plank);
    c = deck + above(vec2(p.x + (n - .5) * .07, h + (h - p.y) * 1.75 + (noise(p * vec2(60., 160.)) - .5) * .02)) * mix(.16, .62, wet) * (1. - d * .35);
  }
  vec2 m = p - vec2(-.045, .165); vec3 k0 = vec3(.012, .015, .02); float sway = m.y * .02;
  float coat = max(abs(m.x) - mix(.047, .027, smoothstep(.05, .27, m.y)), max(.06 - m.y, m.y - .278)); float legs = max(abs(abs(m.x) - .015) - .01, max(-m.y, m.y - .08)); float head = length((m - vec2(.003, .298)) * vec2(1.12, 1)) - .025, hat = min(box(m - vec2(.003, .315), vec2(.036, .003)) - .001, box(m - vec2(.003, .329), vec2(.021, .013)) - .003);
  float bag = min(box(m - vec2(.074, .035), vec2(.026, .034)) - .004, abs(length(m - vec2(.074, .075)) - .012) - .0018); float who = min(min(min(coat, legs), min(head, hat)), bag);
  c = over(c, k0 + vec3(1.3, .78, .36) * smoothstep(-.012, 0., who) * smoothstep(.0, -.03, m.x) * .42, cut(who));
  c = mix(c, vec3(.012, .015, .02), (1. - smoothstep(.0, .055, abs(p.x + .045))) * smoothstep(.165, .15, p.y) * .55 * step(p.y, .165)); return c;
}`,
}

const FRAME = `
void main() {
  vec3 sum = vec3(0);
  for (int j = 0; j < 3; j++) for (int i = 0; i < 3; i++) {
    vec2 at = (gl_FragCoord.xy + (vec2(i, j) - 1.) / 3.) / size.y;
    vec2 p = vec2((at.x - .5 * size.x / size.y) / zoom, .5 + (at.y - .5) / zoom) + look;
    vec3 c = max(scene(p), 0.); sum += 1. - exp(-c * 1.35);
  }
  vec3 c = sum / 9.; c = pow(c, vec3(.82)); c = mix(c, c * c * (3. - 2. * c), .5);
  vec2 v = gl_FragCoord.xy / size - .5; c *= 1. - dot(v, v) * .62;
  c += (hash(gl_FragCoord.xy + 17.) - .5) * .022;
  ink = vec4(c, 1);
}`

/** Where each title's picture comes from, and how its poster is lettered. `at` moves the view for the poster. */
const TITLES = {
  'harbour-lights': { scene: 'lighthouse', at: [0.13, 0], ink: '#ffe7c4', words: [['HARBOUR', 40, 900, 'expanded', 0.075], ['LIGHTS', 40, 900, 'expanded', 0.135]] },
  'night-ferry': { scene: 'ferry', at: [0.02, 0], ink: '#f7d9a8', words: [['NIGHT', 74, 900, 'extra-condensed', 0.79], ['FERRY', 74, 900, 'extra-condensed', 0.905]] },
  'paper-satellites': { scene: 'dish', at: [-0.03, 0], ink: '#ffe3ea', words: [['Paper', 48, 300, 'expanded', 0.09], ['Satellites', 48, 300, 'expanded', 0.165]] },
  'the-long-orchard': { scene: 'orchard', at: [0.16, 0], ink: '#3a1a0a', words: [['The Long', 46, 700, 'normal', 0.09], ['Orchard', 62, 800, 'normal', 0.175]] },
  'winter-frequency': { scene: 'aurora', at: [0.12, 0], ink: '#e6fff6', words: [['WINTER', 33, 500, 'expanded', 0.88, 9], ['FREQUENCY', 33, 500, 'expanded', 0.94, 1]] },
  'northbound-slowly': { scene: 'train', at: [0.23, 0], ink: '#fff2e2', words: [['Northbound,', 47, 800, 'semi-condensed', 0.1], ['slowly', 47, 800, 'semi-condensed', 0.175]] },
  'copper-weather': { scene: 'copper', at: [0.09, 0], ink: '#ffdcae', words: [['COPPER', 66, 800, 'condensed', 0.115], ['WEATHER', 66, 800, 'condensed', 0.215]] },
  'nine-quiet-rooms': { scene: 'corridor', at: [0.0, 0], ink: '#ffd590', words: [['Nine', 42, 600, 'normal', 0.82], ['Quiet', 42, 600, 'normal', 0.885], ['Rooms', 42, 600, 'normal', 0.95]] },
  'orbit-of-small-things': { scene: 'orbit', at: [0.17, 0], ink: '#e9f0ff', words: [['ORBIT', 58, 200, 'expanded', 0.86], ['OF SMALL THINGS', 22, 600, 'expanded', 0.92]] },
  'lanterns-over-osei': { scene: 'lanterns', at: [-0.13, 0], ink: '#ffd9a0', words: [['Lanterns', 52, 750, 'normal', 0.855], ['over Osei', 52, 300, 'normal', 0.94]] },
  'a-map-of-tuesday': { scene: 'city', at: [0.03, 0], ink: '#ffe9dc', words: [['A MAP OF', 26, 700, 'condensed', 0.075, 4], ['TUESDAY', 72, 900, 'condensed', 0.175]] },
  'the-glass-meadow': { scene: 'meadow', at: [0.06, 0], ink: '#14402f', words: [['The Glass', 48, 400, 'normal', 0.09], ['Meadow', 48, 800, 'normal', 0.165]] },
  'salt-and-signal': { scene: 'island', at: [0.13, 0], ink: '#f7efe0', words: [['SALT AND', 38, 800, 'expanded', 0.87], ['SIGNAL', 53, 800, 'expanded', 0.95]] },
  'the-pier': { scene: 'pier', only: 'wide' },
}

/** --draft is quick and rough: a third of the size, for trying things out. */
const draft = process.argv.includes('--draft')
const only = process.argv.slice(2).filter((word) => word !== '--draft')
const jobs = Object.entries(TITLES).filter(([name]) => !only.length || only.includes(name)).flatMap(([name, title]) => [
  { name, kind: 'wide', w: name === 'the-pier' || name === 'harbour-lights' || name === 'night-ferry' ? 1600 : 1120, ...title },
  ...(title.only ? [] : [{ name, kind: 'poster', w: 400, h: 600, ...title }]),
]).map((job) => ({ h: Math.round(job.w * 9 / 16), ...job, draft, code: TOOLS + SCENES[job.scene] + FRAME }))

const browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist'] })
mkdirSync(out, { recursive: true })
try {
  // Four at a time. Each picture is its own page, so one long one holds up nobody.
  const queue = [...jobs]
  await Promise.all(Array.from({ length: 4 }, async () => {
    const page = await browser.newPage()
    await page.setContent(`<style>@font-face{font-family:Archivo;src:url(data:font/woff2;base64,${font});font-weight:100 900;font-stretch:62% 125%}</style><p style="font-family:Archivo">a`)
    for (let job = queue.shift(); job; job = queue.shift()) {
      const data = await page.evaluate(draw, job)
      writeFileSync(join(out, `${job.name}-${job.kind}.webp`), Buffer.from(data.split(',')[1], 'base64'))
      console.log(`${job.name} ${job.kind}: ${(data.length * 0.75 / 1000).toFixed(0)} kB`)
    }
  }))
} finally {
  await browser.close()
}

async function draw({ name, kind, w, h, code, at, ink, words, draft }) {
  if (draft) [w, h] = [Math.round(w / 3), Math.round(h / 3)]
  const glass = Object.assign(document.createElement('canvas'), { width: w, height: h })
  const gl = glass.getContext('webgl2', { preserveDrawingBuffer: true })
  if (!gl) throw new Error('This browser has no WebGL 2')
  const program = gl.createProgram()
  for (const [type, source] of [[gl.VERTEX_SHADER, '#version 300 es\nvoid main(){vec2 p=vec2(gl_VertexID&1,gl_VertexID>>1)*4.-1.;gl_Position=vec4(p,0,1);}'], [gl.FRAGMENT_SHADER, code]]) {
    const shader = gl.createShader(type)
    gl.shaderSource(shader, source)
    gl.compileShader(shader)
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(`${name}: ${gl.getShaderInfoLog(shader)}`)
    gl.attachShader(program, shader)
  }
  gl.linkProgram(program)
  gl.useProgram(program)
  const set = (key, ...values) => gl[`uniform${values.length}f`](gl.getUniformLocation(program, key), ...values)
  set('size', w, h)
  set('zoom', 1)
  set('look', ...(kind === 'poster' ? at : [0, 0]))
  // In strips, so that no single one is long enough to be given up on.
  gl.enable(gl.SCISSOR_TEST)
  for (let y = 0; y < h; y += 60) {
    gl.scissor(0, y, w, 60)
    gl.drawArrays(gl.TRIANGLES, 0, 3)
    gl.finish()
    await new Promise((next) => setTimeout(next))
  }
  const paper = Object.assign(document.createElement('canvas'), { width: w, height: h })
  const pen = paper.getContext('2d')
  pen.drawImage(glass, 0, 0)
  await document.fonts.load('700 20px Archivo')
  if (kind === 'poster') {
    pen.fillStyle = ink
    for (const [text, px, weight, stretch, y, spacing = 0] of words) {
      pen.font = `${weight} ${px * 1.12}px Archivo`
      pen.fontStretch = stretch
      pen.letterSpacing = `${spacing || -px * 0.018}px`
      const wide = pen.measureText(text).width
      const fit = Math.min(1, (w - 52) / wide)
      pen.save()
      pen.translate(26, y * h)
      pen.scale(fit, fit)
      pen.textBaseline = 'middle'
      pen.fillText(text, 0, 0)
      pen.restore()
    }
  }
  if (name === 'the-pier') {
    // The sign in the picture. What the styled subtitle beside it translates.
    const [x, y] = [w / 2 - 0.42 * h, (1 - 0.665) * h]
    pen.fillStyle = '#1b2a2f'
    pen.textAlign = 'center'
    pen.textBaseline = 'middle'
    pen.font = `${0.082 * h}px IPAGothic`
    for (const nudge of [-1, 0, 1]) pen.fillText('夜行フェリー', x + nudge, y - 0.026 * h)
    pen.font = `${0.045 * h}px IPAGothic`
    pen.letterSpacing = `${0.012 * h}px`
    for (const nudge of [-0.5, 0.5]) pen.fillText('のりば', x + nudge, y + 0.046 * h)
  }
  return paper.toDataURL('image/webp', kind === 'poster' ? 0.8 : 0.78)
}
