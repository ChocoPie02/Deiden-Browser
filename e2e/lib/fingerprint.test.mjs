import assert from "node:assert/strict";
import test from "node:test";
import { fingerprintScript, personaMismatches } from "./fingerprint.mjs";

const persona = {
  os: { platform: "Win32" },
  cpu: { cores: 8 },
  memory_gb: 16,
  max_touch_points: 0,
  screen: { width: 1920, height: 1080, color_depth: 24, device_pixel_ratio: 1 },
  gpu: {
    webgl_vendor: "Google Inc. (NVIDIA)",
    webgl_renderer: "ANGLE (NVIDIA)",
  },
};

const matching = {
  platform: "Win32",
  hardwareConcurrency: 8,
  deviceMemory: 8,
  maxTouchPoints: 0,
  timezone: "Asia/Jakarta",
  screen: { width: 1920, height: 1080, colorDepth: 24 },
  devicePixelRatio: 1,
  webgl: { vendor: "Google Inc. (NVIDIA)", renderer: "ANGLE (NVIDIA)" },
  webdriver: false,
};

test("a profile that presents its persona has no mismatches", () => {
  assert.deepEqual(
    personaMismatches(persona, matching, { timezone: "Asia/Jakarta" }),
    [],
  );
});

test("each differing fact is named", () => {
  const mismatches = personaMismatches(
    persona,
    {
      ...matching,
      platform: "Linux x86_64",
      deviceMemory: 4,
      webdriver: true,
      webgl: { vendor: "Mesa", renderer: "llvmpipe" },
      screen: { width: 800, height: 600, colorDepth: 24 },
    },
    { timezone: "Europe/Berlin" },
  );
  assert.deepEqual(mismatches.map((mismatch) => mismatch.field).sort(), [
    "deviceMemory",
    "platform",
    "screen",
    "timezone",
    "webdriver",
    "webgl.renderer",
    "webgl.vendor",
  ]);
});

test("fingerprintjs ships with the harness", () => {
  assert.match(fingerprintScript().toString("utf8", 0, 4096), /FingerprintJS/);
});
