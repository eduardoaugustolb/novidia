import { afterEach, expect, test } from "bun:test";
import { isBlockedNoiseUrl, isBlockedSlimUrl, slimAssetsEnabled } from "../backend/playground/network";

const prevBlockNoise = process.env.PLAYGROUND_BLOCK_NOISE;
const prevSlimAssets = process.env.PLAYGROUND_SLIM_ASSETS;

afterEach(() => {
  if (prevBlockNoise === undefined) delete process.env.PLAYGROUND_BLOCK_NOISE;
  else process.env.PLAYGROUND_BLOCK_NOISE = prevBlockNoise;
  if (prevSlimAssets === undefined) delete process.env.PLAYGROUND_SLIM_ASSETS;
  else process.env.PLAYGROUND_SLIM_ASSETS = prevSlimAssets;
});

test("bloqueia apenas trackers, ads, analytics e OneTrust, preservando NVIDIA, hCaptcha e AWS WAF", () => {
  const blocked = [
    "https://assets.adobedtm.com/5d4962a43b79/launch.min.js",
    "https://cdn.cookielaw.org/scripttemplates/otSDKStub.js",
    "https://geolocation.onetrust.com/cookieconsentpub/v1/geo/location",
    "https://images.nvidia.com/aem-dam/Solutions/ot-js/ot-custom.js",
    "https://api2.amplitude.com/2/httpapi",
    "https://t.contentsquare.net/uxa/123.js",
    "https://static.hotjar.com/c/hotjar-123.js",
    "https://browser-intake-datadoghq.com/api/v2/rum",
    "https://googleads.g.doubleclick.net/pagead/viewthroughconversion",
    "https://px.ads.linkedin.com/collect",
    "https://b.6sc.co/v1/ping",
  ];
  for (const url of blocked) {
    expect(isBlockedNoiseUrl(url)).toBe(true);
  }

  const allowed = [
    "https://build.nvidia.com/minimaxai/minimax-m3.1-flash/playground",
    "https://buildapi.ngc.nvidia.com/v2/predict/models/qc69jvmznzxy/minimax-m3.1-flash",
    "https://api.ngc.nvidia.com/v2/users/me",
    "https://login.nvgs.nvidia.com/authorize",
    "https://js.hcaptcha.com/1/api.js",
    "https://api.hcaptcha.com/checksiteconfig",
    "https://newassets.hcaptcha.com/captcha/v1/static/hcaptcha.html",
    "https://68c954a0bced.058dfa75.us-west-2.token.awswaf.com/68c954a0bced/adcd0eaeede1/challenge.js",
    "http://127.0.0.1:8788/",
    "http://localhost:8788/v1/chat/completions",
  ];
  for (const url of allowed) {
    expect(isBlockedNoiseUrl(url)).toBe(false);
  }
});

test("isBlockedSlimUrl bloqueia imagens, fontes e mídia de UI preservando hCaptcha, WAF e endpoints", () => {
  delete process.env.PLAYGROUND_SLIM_ASSETS;
  expect(slimAssetsEnabled()).toBe(true);

  const blocked = [
    "https://build.nvidia.com/assets/hero-banner.webp?v=2",
    "https://images.nvidia.com/aem-dam/model-thumb.png",
    "https://build.nvidia.com/fonts/nvidia-sans.woff2",
    "https://assets.nvidia.com/demo/preview.mp4",
  ];
  for (const url of blocked) {
    expect(isBlockedSlimUrl(url)).toBe(true);
  }

  const allowed = [
    "https://build.nvidia.com/assets/app.js",
    "https://build.nvidia.com/assets/app.css",
    "https://buildapi.ngc.nvidia.com/v2/predict/models/qc69jvmznzxy/minimax-m3.1-flash",
    "https://newassets.hcaptcha.com/captcha/v1/tile.png",
    "https://imgs.hcaptcha.com/challenge/img.jpg",
    "https://68c954a0bced.token.awswaf.com/68c954a0bced/sprite.png",
    "https://login.nvgs.nvidia.com/logo.png",
    "http://127.0.0.1:8788/logo.png",
    "data:image/png;base64,AAAA",
  ];
  for (const url of allowed) {
    expect(isBlockedSlimUrl(url)).toBe(false);
  }

  process.env.PLAYGROUND_SLIM_ASSETS = "off";
  expect(slimAssetsEnabled()).toBe(false);
});
