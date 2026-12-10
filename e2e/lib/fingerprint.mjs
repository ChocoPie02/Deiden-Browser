/**
 * The fingerprint QA harness (plan step 6.6): fingerprintjs v5 served from
 * the fixture server, with no network, and the checks of what a Fury
 * profile reports against the persona it was given.
 */
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);

/** fingerprintjs's ESM build, served as `/fingerprintjs.js`. */
export function fingerprintScript() {
  return readFileSync(
    require.resolve("@fingerprintjs/fingerprintjs/dist/fp.esm.js"),
  );
}

/**
 * A page that loads fingerprintjs and leaves `window.__fp`: the visitor id,
 * and the device facts a persona sets, read the way a site reads them.
 */
export function fingerprintPage() {
  return `<!doctype html>
<html><head><meta charset="utf-8"><title>fingerprint</title></head>
<body>
<script type="module">
import FingerprintJS from "/fingerprintjs.js";
function webgl() {
  const gl = document.createElement("canvas").getContext("webgl");
  if (!gl) return { vendor: null, renderer: null };
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  return info
    ? {
        vendor: gl.getParameter(info.UNMASKED_VENDOR_WEBGL),
        renderer: gl.getParameter(info.UNMASKED_RENDERER_WEBGL),
      }
    : { vendor: null, renderer: null };
}
try {
  const agent = await FingerprintJS.load({ monitoring: false });
  const result = await agent.get();
  window.__fp = {
    visitorId: result.visitorId,
    confidence: result.confidence.score,
    userAgent: navigator.userAgent,
    platform: navigator.platform,
    hardwareConcurrency: navigator.hardwareConcurrency,
    deviceMemory: navigator.deviceMemory ?? null,
    maxTouchPoints: navigator.maxTouchPoints,
    languages: [...navigator.languages],
    timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    screen: {
      width: screen.width,
      height: screen.height,
      availWidth: screen.availWidth,
      availHeight: screen.availHeight,
      colorDepth: screen.colorDepth,
    },
    devicePixelRatio: window.devicePixelRatio,
    webgl: webgl(),
    webdriver: navigator.webdriver,
  };
} catch (error) {
  window.__fp = { error: String(error) };
}
</script>
</body></html>`;
}

/**
 * `navigator.deviceMemory` is a power of two; older Chromium caps it at 8,
 * newer at 32 (Chromium 158 reports 16 on a 16 GB machine).
 */
function deviceMemoryBuckets(gb) {
  const bucket = (cap) =>
    2 ** Math.floor(Math.log2(Math.min(Math.max(gb, 0.25), cap)));
  return new Set([bucket(8), bucket(32)]);
}

/**
 * Where what the page reports differs from the persona. Empty when the
 * profile presents the device it was given. `timezone`, when passed, is the
 * zone the profile's proxy exit should give it.
 */
export function personaMismatches(persona, reported, { timezone } = {}) {
  const mismatches = [];
  const expect = (field, want, got) => {
    if (want !== got) mismatches.push({ field, want, got });
  };
  expect("platform", persona.os.platform, reported.platform);
  expect(
    "hardwareConcurrency",
    persona.cpu.cores,
    reported.hardwareConcurrency,
  );
  const memory = deviceMemoryBuckets(persona.memory_gb);
  if (reported.deviceMemory !== null && !memory.has(reported.deviceMemory)) {
    mismatches.push({
      field: "deviceMemory",
      want: [...memory],
      got: reported.deviceMemory,
    });
  }
  expect(
    "maxTouchPoints",
    persona.max_touch_points ?? 0,
    reported.maxTouchPoints,
  );
  // A desktop profile reports the monitor it runs on, not the persona's size
  // (Fury's MONITOR_KEYS): only headless Chrome's virtual 800x600 is wrong.
  if (reported.screen.width === 800 && reported.screen.height === 600) {
    mismatches.push({
      field: "screen",
      want: "the monitor",
      got: "800x600",
    });
  }
  expect(
    "screen.colorDepth",
    persona.screen.color_depth,
    reported.screen.colorDepth,
  );
  expect("webgl.vendor", persona.gpu.webgl_vendor, reported.webgl.vendor);
  expect("webgl.renderer", persona.gpu.webgl_renderer, reported.webgl.renderer);
  if (reported.webdriver) {
    mismatches.push({ field: "webdriver", want: false, got: true });
  }
  if (timezone) expect("timezone", timezone, reported.timezone);
  return mismatches;
}
