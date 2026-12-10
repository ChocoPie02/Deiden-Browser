// Renders SVG files to PNG with Chromium: node render.mjs <jobs.json>
// jobs: [{ "svg": "<path>", "out": "<path>", "size": 512, "background": "#fff"? }]
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

// require() so NODE_PATH can point at a global playwright install.
const { chromium } = createRequire(import.meta.url)("playwright");

const jobs = JSON.parse(readFileSync(process.argv[2], "utf8"));
const browser = await chromium.launch();
const page = await browser.newPage({ deviceScaleFactor: 1 });
for (const job of jobs) {
  const svg = readFileSync(job.svg, "utf8").replace(
    "<svg ",
    `<svg width="${job.size}" height="${job.size}" `,
  );
  await page.setViewportSize({ width: job.size, height: job.size });
  await page.setContent(
    `<html><body style="margin:0;background:${job.background ?? "transparent"}">${svg}</body></html>`,
  );
  await page.screenshot({
    path: job.out,
    omitBackground: !job.background,
    clip: { x: 0, y: 0, width: job.size, height: job.size },
  });
}
await browser.close();
