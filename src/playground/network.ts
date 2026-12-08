import type { BrowserContext } from "playwright";

export const blockedNoiseHosts = [
  "adobedtm.com",
  "omtrdc.net",
  "demdex.net",
  "2o7.net",
  "everesttech.net",
  "amplitude.com",
  "contentsquare.net",
  "contentsquare.com",
  "hotjar.com",
  "hotjar.io",
  "datadoghq.com",
  "browser-intake-datadoghq.com",
  "segment.io",
  "segment.com",
  "googletagmanager.com",
  "google-analytics.com",
  "doubleclick.net",
  "googlesyndication.com",
  "googleadservices.com",
  "licdn.com",
  "linkedin.com",
  "facebook.net",
  "facebook.com",
  "redditstatic.com",
  "reddit.com",
  "bing.com",
  "6sc.co",
  "6sense.com",
  "cookielaw.org",
  "onetrust.com",
] as const;

export function noiseBlockingEnabled(): boolean {
  const value = (process.env.PLAYGROUND_BLOCK_NOISE ?? "").trim().toLowerCase();
  return value !== "off" && value !== "0" && value !== "false";
}

export function slimAssetsEnabled(): boolean {
  const value = (process.env.PLAYGROUND_SLIM_ASSETS ?? "").trim().toLowerCase();
  return value !== "off" && value !== "0" && value !== "false";
}

const preservedAssetHosts = [
  "hcaptcha.com",
  "awswaf.com",
  "nvgs.nvidia.com",
  "buildapi.ngc.nvidia.com",
  "api.ngc.nvidia.com",
] as const;

const slimBlockedExtension = /\.(?:woff2?|ttf|otf|eot|mp4|webm|m4v|mov|mp3|wav|ogg|m4a|png|jpe?g|gif|webp|avif|bmp|ico)$/i;

export function isBlockedSlimUrl(rawUrl: string): boolean {
  const parsed = URL.parse(rawUrl);
  if (!parsed || (parsed.protocol !== "http:" && parsed.protocol !== "https:")) return false;
  const hostname = parsed.hostname.toLowerCase();
  if (hostname === "127.0.0.1" || hostname === "localhost" || hostname === "[::1]") return false;
  if (preservedAssetHosts.some(host => hostname === host || hostname.endsWith(`.${host}`))) return false;
  return slimBlockedExtension.test(parsed.pathname);
}

export function isBlockedNoiseUrl(rawUrl: string): boolean {
  const parsed = URL.parse(rawUrl);
  if (!parsed || (parsed.protocol !== "http:" && parsed.protocol !== "https:")) return false;
  const hostname = parsed.hostname.toLowerCase();
  if (hostname === "127.0.0.1" || hostname === "localhost" || hostname === "[::1]") return false;
  if (hostname === "images.nvidia.com" && parsed.pathname.toLowerCase().startsWith("/aem-dam/solutions/ot-js/")) {
    return true;
  }
  return blockedNoiseHosts.some(host => hostname === host || hostname.endsWith(`.${host}`));
}

export async function installNoiseBlocker(
  context: BrowserContext,
  options: { slimAssets?: boolean } = {},
): Promise<void> {
  if (typeof (context as any)?.route !== "function") return;
  const blockNoise = noiseBlockingEnabled();
  const blockSlim = Boolean(options.slimAssets) && slimAssetsEnabled();
  if (!blockNoise && !blockSlim) return;
  await context.route(
    url => (blockNoise && isBlockedNoiseUrl(url.href)) || (blockSlim && isBlockedSlimUrl(url.href)),
    route => route.abort("blockedbyclient").catch(() => {}),
  );
}
