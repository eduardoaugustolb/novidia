import { execFileSync } from "node:child_process";
import { chromium, type Browser } from "playwright";

/**
 * Identidade de dispositivo por sessão.
 *
 * Cada conta (contexto do Chromium) e cada chave da API recebe uma identidade
 * estável derivada do próprio nome: reiniciar o proxy não muda a impressão
 * digital, mas contas diferentes parecem máquinas diferentes. A máscara cobre
 * o que o site consegue observar no handshake: user agent, plataforma, tela,
 * fuso, idioma, GPU exposta pelo WebGL, threads e memória. O IP depende de um
 * proxy configurado no ambiente (`PLAYGROUND_PROXY*`).
 */

export type BrowserLaunchOptions = NonNullable<Parameters<typeof chromium.launch>[0]>;
export type ContextOptions = NonNullable<Parameters<Browser["newContext"]>[0]>;
type LaunchOptions = NonNullable<Parameters<typeof chromium.launchPersistentContext>[1]>;

type Os = "windows" | "macos" | "linux";

type Preset = {
  name: string;
  os: Os;
  width: number;
  height: number;
  deviceScaleFactor: number;
  locale: string;
  languages: string[];
  timezone: string;
  latitude: number;
  longitude: number;
  cores: number;
  memory: number;
  platformVersion: string;
  webglVendor: string;
  webglRenderer: string;
};

const presets: Preset[] = [
  {
    name: "windows-1920", os: "windows", width: 1920, height: 1080, deviceScaleFactor: 1,
    locale: "en-US", languages: ["en-US", "en"], timezone: "America/New_York",
    latitude: 40.7128, longitude: -74.006, cores: 8, memory: 8, platformVersion: "15.0.0",
    webglVendor: "Google Inc. (Intel)",
    webglRenderer: "ANGLE (Intel, Intel(R) UHD Graphics 630 Direct3D11 vs_5_0 ps_5_0, D3D11)",
  },
  {
    name: "windows-2560", os: "windows", width: 2560, height: 1440, deviceScaleFactor: 1,
    locale: "pt-BR", languages: ["pt-BR", "pt", "en"], timezone: "America/Sao_Paulo",
    latitude: -23.5505, longitude: -46.6333, cores: 12, memory: 8, platformVersion: "15.0.0",
    webglVendor: "Google Inc. (NVIDIA)",
    webglRenderer: "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)",
  },
  {
    name: "macbook-14", os: "macos", width: 1512, height: 982, deviceScaleFactor: 2,
    locale: "en-US", languages: ["en-US", "en"], timezone: "America/Los_Angeles",
    latitude: 37.7749, longitude: -122.4194, cores: 8, memory: 8, platformVersion: "14.5.0",
    webglVendor: "Google Inc. (Apple)",
    webglRenderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)",
  },
  {
    name: "macbook-16", os: "macos", width: 1728, height: 1117, deviceScaleFactor: 2,
    locale: "pt-BR", languages: ["pt-BR", "pt", "en"], timezone: "America/Sao_Paulo",
    latitude: -23.5505, longitude: -46.6333, cores: 10, memory: 8, platformVersion: "14.5.0",
    webglVendor: "Google Inc. (Apple)",
    webglRenderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M1 Pro, Unspecified Version)",
  },
  {
    name: "windows-1440", os: "windows", width: 1440, height: 900, deviceScaleFactor: 1,
    locale: "en-GB", languages: ["en-GB", "en"], timezone: "Europe/London",
    latitude: 51.5074, longitude: -0.1278, cores: 8, memory: 8, platformVersion: "15.0.0",
    webglVendor: "Google Inc. (AMD)",
    webglRenderer: "ANGLE (AMD, AMD Radeon RX 6600 Direct3D11 vs_5_0 ps_5_0, D3D11)",
  },
  {
    name: "macbook-13", os: "macos", width: 1280, height: 800, deviceScaleFactor: 2,
    locale: "en-CA", languages: ["en-CA", "en"], timezone: "America/Toronto",
    latitude: 43.6532, longitude: -79.3832, cores: 8, memory: 8, platformVersion: "14.5.0",
    webglVendor: "Google Inc. (Apple)",
    webglRenderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M3, Unspecified Version)",
  },
  {
    name: "linux-1920", os: "linux", width: 1920, height: 1080, deviceScaleFactor: 1,
    locale: "en-GB", languages: ["en-GB", "en"], timezone: "Europe/London",
    latitude: 51.5074, longitude: -0.1278, cores: 16, memory: 8, platformVersion: "6.5.0",
    webglVendor: "Google Inc. (Intel)",
    webglRenderer: "ANGLE (Intel, Mesa Intel(R) UHD Graphics 620 (KBL GT2), OpenGL 4.6 (Core Profile) Mesa 23.2.1)",
  },
  {
    name: "windows-1366", os: "windows", width: 1366, height: 768, deviceScaleFactor: 1,
    locale: "es-ES", languages: ["es-ES", "es", "en"], timezone: "Europe/Madrid",
    latitude: 40.4168, longitude: -3.7038, cores: 4, memory: 4, platformVersion: "10.0.0",
    webglVendor: "Google Inc. (Intel)",
    webglRenderer: "ANGLE (Intel, Intel(R) HD Graphics 620 Direct3D11 vs_5_0 ps_5_0, D3D11)",
  },
  {
    name: "mac-1440", os: "macos", width: 1440, height: 900, deviceScaleFactor: 2,
    locale: "pt-PT", languages: ["pt-PT", "pt", "en"], timezone: "Europe/Lisbon",
    latitude: 38.7223, longitude: -9.1393, cores: 8, memory: 8, platformVersion: "14.5.0",
    webglVendor: "Google Inc. (Apple)",
    webglRenderer: "ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)",
  },
  {
    name: "linux-2560", os: "linux", width: 2560, height: 1440, deviceScaleFactor: 1,
    locale: "de-DE", languages: ["de-DE", "de", "en"], timezone: "Europe/Berlin",
    latitude: 52.52, longitude: 13.405, cores: 12, memory: 8, platformVersion: "6.5.0",
    webglVendor: "Google Inc. (AMD)",
    webglRenderer: "ANGLE (AMD, AMD Radeon RX 6700 XT (RADV NAVI22), OpenGL 4.6 (Core Profile) Mesa 23.2.1)",
  },
  {
    name: "linux-1920-nv", os: "linux", width: 1920, height: 1080, deviceScaleFactor: 1,
    locale: "pt-BR", languages: ["pt-BR", "pt", "en"], timezone: "America/Sao_Paulo",
    latitude: -23.5505, longitude: -46.6333, cores: 12, memory: 8, platformVersion: "6.5.0",
    webglVendor: "Google Inc. (NVIDIA)",
    webglRenderer: "ANGLE (NVIDIA, NVIDIA GeForce RTX 3060/PCIe/SSE2, OpenGL 4.6.0 NVIDIA 550.54.14)",
  },
  {
    name: "linux-1366", os: "linux", width: 1366, height: 768, deviceScaleFactor: 1,
    locale: "en-US", languages: ["en-US", "en"], timezone: "America/New_York",
    latitude: 40.7128, longitude: -74.006, cores: 8, memory: 8, platformVersion: "6.5.0",
    webglVendor: "Google Inc. (Intel)",
    webglRenderer: "ANGLE (Intel, Mesa Intel(R) Iris(R) Xe Graphics (TGL GT2), OpenGL 4.6 (Core Profile) Mesa 23.2.1)",
  },
];

const agentPlatform: Record<Os, string> = {
  windows: "Windows NT 10.0; Win64; x64",
  macos: "Macintosh; Intel Mac OS X 10_15_7",
  linux: "X11; Linux x86_64",
};

const navigatorPlatform: Record<Os, string> = {
  windows: "Win32",
  macos: "MacIntel",
  linux: "Linux x86_64",
};

const clientHintPlatform: Record<Os, string> = {
  windows: "Windows",
  macos: "macOS",
  linux: "Linux",
};

export type DeviceIdentity = {
  name: string;
  os: Os;
  locale: string;
  languages: string[];
  timezone: string;
  deviceScaleFactor: number;
  screen: { width: number; height: number };
  viewport: { width: number; height: number };
  colorScheme: "light";
  hardwareConcurrency: number;
  deviceMemory: number;
  geolocation: { latitude: number; longitude: number };
  webglVendor: string;
  webglRenderer: string;
  /** `null` quando a versão do Chromium não pôde ser detectada. */
  userAgent: string | null;
  build: string | null;
};

const identities = new Map<string, DeviceIdentity>();
/** Quantas vezes a máscara de cada conta já foi trocada nesta execução. */
const rotations = new Map<string, number>();
let buildVersion: string | null | undefined;

/** Versão do Chromium instalado, usada para não contradizer o user agent. */
export function chromiumBuild() {
  if (buildVersion !== undefined) return buildVersion;
  buildVersion = null;
  try {
    // Precisa ser o mesmo binário que a CLI lança, senão o user agent mente.
    const binary = process.env.CHROMIUM_PATH
      || (globalThis as any).Bun?.which?.("chromium")
      || chromium.executablePath();
    const output = execFileSync(binary, ["--version"], { encoding: "utf8", timeout: 15_000 });
    buildVersion = output.match(/\b(\d+\.\d+\.\d+\.\d+)\b/)?.[1] ?? null;
  } catch {
    buildVersion = null;
  }
  return buildVersion;
}

export function maskEnabled() {
  const value = (process.env.PLAYGROUND_DEVICE_MASK ?? "").trim().toLowerCase();
  return value !== "off" && value !== "0" && value !== "false";
}

/** Hash FNV-1a: estável entre processos, sem dependência de aleatoriedade. */
function seedFor(name: string) {
  let hash = 2166136261;
  for (let index = 0; index < name.length; index++) {
    hash ^= name.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return hash >>> 0;
}

export function hostOs(): Os {
  if (process.platform === "darwin") return "macos";
  if (process.platform === "win32") return "windows";
  return "linux";
}

/** Variante atual da máscara de uma conta. Começa em zero e só muda em `rotateIdentity`. */
export function identityVariant(name: string) {
  return rotations.get(name) ?? 0;
}

/**
 * Avança a máscara da conta para a próxima variante: outro preset de
 * dispositivo (tela, GPU, fuso, idioma) e, quando houver lista de proxies, o
 * próximo IP da lista. A troca vale para o próximo contexto de navegador ou a
 * próxima requisição assinada com essa identidade.
 */
export function rotateIdentity(name: string) {
  const variant = identityVariant(name) + 1;
  rotations.set(name, variant);
  return variant;
}

/** Descarta as trocas acumuladas (usado em testes e ao reaproveitar um nome). */
export function resetIdentityVariant(name: string) {
  rotations.delete(name);
}

export function identityFor(name: string): DeviceIdentity {
  const variant = identityVariant(name);
  const cacheKey = name + "\u0000" + variant;
  const cached = identities.get(cacheKey);
  if (cached) return cached;
  const osPresets = presets.filter(entry => entry.os === hostOs());
  const preset = osPresets[(seedFor(name) + variant) % osPresets.length]!;
  const key = name.toUpperCase().replace(/[^A-Z0-9]+/g, "_");
  const locale = process.env["PLAYGROUND_LOCALE_" + key]?.trim()
    || process.env.PLAYGROUND_LOCALE?.trim() || preset.locale;
  const timezone = process.env["PLAYGROUND_TIMEZONE_" + key]?.trim()
    || process.env.PLAYGROUND_TIMEZONE?.trim() || preset.timezone;
  const languages = locale === preset.locale
    ? preset.languages
    : [...new Set([locale, locale.split("-")[0], "en"])];
  const build = chromiumBuild();
  const userAgent = build
    ? "Mozilla/5.0 (" + agentPlatform[preset.os] + ") AppleWebKit/537.36 (KHTML, like Gecko) Chrome/" + build + " Safari/537.36"
    : null;
  const identity: DeviceIdentity = {
    name: preset.name,
    os: preset.os,
    locale,
    languages,
    timezone,
    deviceScaleFactor: preset.deviceScaleFactor,
    screen: { width: preset.width, height: preset.height },
    // A barra do navegador consome uma faixa fixa da altura útil.
    viewport: { width: preset.width, height: Math.max(600, preset.height - 120) },
    colorScheme: "light",
    hardwareConcurrency: preset.cores,
    deviceMemory: preset.memory,
    geolocation: { latitude: preset.latitude, longitude: preset.longitude },
    webglVendor: preset.webglVendor,
    webglRenderer: preset.webglRenderer,
    userAgent,
    build,
  };
  identities.set(cacheKey, identity);
  return identity;
}

function acceptLanguage(identity: DeviceIdentity) {
  return identity.languages.map((language, index) => language + (index ? ";q=0." + Math.max(5, 9 - index) : "")).join(", ");
}

/** Proxy estável por conta: direto, por nome ou sorteado de uma lista. */
export function proxyFor(name: string, index?: number) {
  const key = name.toUpperCase().replace(/[^A-Z0-9]+/g, "_");
  const direct = process.env["PLAYGROUND_PROXY_" + name]?.trim();
  if (direct) return direct;
  const named = process.env["PLAYGROUND_PROXY_" + key]?.trim();
  if (named) return named;
  const pool = (process.env.PLAYGROUND_PROXIES ?? "").split(",").map(entry => entry.trim()).filter(Boolean);
  if (pool.length) {
    // A variante da máscara também anda pela lista, senão o IP continuaria o
    // mesmo depois de uma troca e o 429 voltaria no perfis seguintes.
    const slot = index === undefined
      ? (seedFor(name) + identityVariant(name)) % pool.length
      : index % pool.length;
    return pool[slot];
  }
  return process.env.PLAYGROUND_PROXY?.trim() || undefined;
}

export function hasConfiguredProxy() {
  if (process.env.PLAYGROUND_PROXY?.trim() || process.env.PLAYGROUND_PROXIES?.trim()) return true;
  for (const [key, value] of Object.entries(process.env)) {
    if (key.startsWith("PLAYGROUND_PROXY_") && value?.trim()) return true;
  }
  return false;
}

function playwrightProxy(value: string): ContextOptions["proxy"] {
  try {
    const url = new URL(value);
    const protocol = url.protocol === "socks5:" || url.protocol === "socks4:" ? url.protocol : "http:";
    return {
      server: protocol + "//" + url.host,
      ...(url.username ? { username: decodeURIComponent(url.username) } : {}),
      ...(url.password ? { password: decodeURIComponent(url.password) } : {}),
    };
  } catch {
    // Aceita também "host:porta" sem esquema.
    return { server: "http://" + value };
  }
}

function brands(identity: DeviceIdentity) {
  const major = identity.build?.split(".")[0];
  return major
    ? [{ brand: "Chromium", version: major }, { brand: "Not_A Brand", version: "24" }]
    : [];
}

/** Script injetado antes de qualquer navegação em todas as páginas do perfil. */
export function deviceScript(name: string, nativeViewport = false) {
  const identity = identityFor(name);
  const major = identity.build?.split(".")[0];
  const data = {
    nativeViewport,
    userAgent: identity.userAgent,
    platform: navigatorPlatform[identity.os],
    language: identity.languages[0],
    languages: identity.languages,
    timezone: identity.timezone,
    hardwareConcurrency: identity.hardwareConcurrency,
    deviceMemory: identity.deviceMemory,
    deviceScaleFactor: identity.deviceScaleFactor,
    screen: identity.screen,
    viewport: identity.viewport,
    webglVendor: identity.webglVendor,
    webglRenderer: identity.webglRenderer,
    clientHints: major ? {
      brands: brands(identity),
      fullVersionList: brands(identity).map(brand => ({ brand: brand.brand, version: identity.build })),
      platform: clientHintPlatform[identity.os],
      platformVersion: identity.os === "macos" ? "14.5.0" : identity.os === "windows" ? "15.0.0" : "6.5.0",
      architecture: "x86",
      bitness: "64",
      uaFullVersion: identity.build,
    } : null,
  };
  return `(() => {
  const data = ${JSON.stringify(data)};
  const define = (target, key, value) => {
    if (!target) return;
    try { Object.defineProperty(target, key, { configurable: true, get: () => value }); } catch (error) {}
  };
  if (typeof Navigator !== "undefined") {
    define(Navigator.prototype, "webdriver", false);
    define(Navigator.prototype, "platform", data.platform);
    define(Navigator.prototype, "language", data.language);
    define(Navigator.prototype, "languages", Object.freeze(data.languages.slice()));
    define(Navigator.prototype, "hardwareConcurrency", data.hardwareConcurrency);
    define(Navigator.prototype, "deviceMemory", data.deviceMemory);
    if (data.userAgent) {
      define(Navigator.prototype, "userAgent", data.userAgent);
      define(Navigator.prototype, "appVersion", data.userAgent.replace(/^Mozilla\\//, ""));
      define(Navigator.prototype, "vendor", "Google Inc.");
    }
    if (data.clientHints) {
      const hints = data.clientHints;
      define(Navigator.prototype, "userAgentData", {
        brands: hints.brands,
        mobile: false,
        platform: hints.platform,
        getHighEntropyValues: async (requested) => {
          const values = {
            brands: hints.brands, mobile: false, platform: hints.platform,
            platformVersion: hints.platformVersion, architecture: hints.architecture,
            bitness: hints.bitness, model: "", uaFullVersion: hints.uaFullVersion,
            fullVersionList: hints.fullVersionList,
          };
          const wanted = Array.isArray(requested) ? requested : [];
          return wanted.length ? Object.fromEntries(wanted.filter(key => key in values).map(key => [key, values[key]])) : values;
        },
        toJSON: () => ({ brands: hints.brands, mobile: false, platform: hints.platform }),
      });
    }
  }
  if (!data.nativeViewport && typeof Screen !== "undefined") {
    define(Screen.prototype, "width", data.screen.width);
    define(Screen.prototype, "height", data.screen.height);
    define(Screen.prototype, "availWidth", data.screen.width);
    define(Screen.prototype, "availHeight", data.screen.height - 40);
    define(Screen.prototype, "availLeft", 0);
    define(Screen.prototype, "availTop", 0);
    define(Screen.prototype, "colorDepth", 24);
    define(Screen.prototype, "pixelDepth", 24);
  }
  if (!data.nativeViewport && typeof window !== "undefined") {
    define(window, "outerWidth", data.viewport.width);
    define(window, "outerHeight", data.viewport.height + 88);
    define(window, "devicePixelRatio", data.deviceScaleFactor);
    define(window, "screenX", 0);
    define(window, "screenY", 0);
  }
  const patch = (prototype) => {
    if (!prototype || typeof prototype.getParameter !== "function") return;
    const original = prototype.getParameter;
    prototype.getParameter = function (parameter) {
      if (parameter === 37445) return data.webglVendor;
      if (parameter === 37446) return data.webglRenderer;
      return original.apply(this, arguments);
    };
  };
  if (typeof WebGLRenderingContext !== "undefined") patch(WebGLRenderingContext.prototype);
  if (typeof WebGL2RenderingContext !== "undefined") patch(WebGL2RenderingContext.prototype);
})();`;
}

const processArgs = [
  "--disable-blink-features=AutomationControlled",
  "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
  "--webrtc-ip-handling-policy=disable_non_proxied_udp",
];

const slimHeadlessArgs = [
  "--disable-dev-shm-usage",
  "--disable-background-networking",
  "--disable-sync",
  "--disable-default-apps",
  "--disable-extensions",
  "--metrics-recording-only",
  "--no-first-run",
  "--mute-audio",
  "--js-flags=--max-old-space-size=256",
];

const ignoredDefaultArgs = [
  "--enable-automation",
];

/** Opções de processo para o Chromium compartilhado por todas as contas. */
export function sharedBrowserLaunchOptions(
  base: BrowserLaunchOptions = {},
  config: { perContextProxy?: boolean } = {},
): BrowserLaunchOptions {
  const ignored = base.ignoreDefaultArgs;
  const ignoredArgs = Array.isArray(ignored)
    ? ignored
    : typeof ignored === "string" ? [ignored] : [];
  const headless = base.headless !== false;
  const options: BrowserLaunchOptions = {
    ...base,
    args: [...new Set([...(base.args ?? []), ...processArgs, ...(headless ? slimHeadlessArgs : [])])],
    // O Playwright desliga o throttling para não atrasar testes. Em produção,
    // isso mantém cada página ociosa do Playground consumindo uma CPU inteira.
    ignoreDefaultArgs: ignored === true ? true : [...new Set([...ignoredArgs, ...ignoredDefaultArgs])],
  };
  if (config.perContextProxy && process.platform !== "linux" && !base.proxy) {
    options.proxy = { server: "http://per-context" };
  }
  return options;
}

/** Opções isoladas por conta para `browser.newContext()`. */
export function deviceContextOptions(
  name: string,
  base: ContextOptions = {},
  config: { sharedProxyPlaceholder?: boolean; nativeViewport?: boolean; deviceMask?: boolean } = {},
): ContextOptions {
  const identity = identityFor(name);
  const proxy = proxyFor(name);
  const options: ContextOptions = { ...base };
  if (proxy) options.proxy = playwrightProxy(proxy);
  else if (config.sharedProxyPlaceholder && process.platform !== "linux" && !base.proxy) {
    options.proxy = { server: "http://per-context", bypass: "*" };
  }
  if (config.nativeViewport) options.viewport = null;
  if (!(config.deviceMask ?? maskEnabled())) return options;
  return {
    ...options,
    ...(identity.userAgent ? { userAgent: identity.userAgent } : {}),
    ...(!config.nativeViewport ? {
      viewport: identity.viewport,
      screen: identity.screen,
      deviceScaleFactor: identity.deviceScaleFactor,
    } : {}),
    locale: identity.locale,
    timezoneId: identity.timezone,
    colorScheme: identity.colorScheme,
    hasTouch: false,
    isMobile: false,
    permissions: ["geolocation"],
    geolocation: identity.geolocation,
    extraHTTPHeaders: {
      ...(base.extraHTTPHeaders ?? {}),
      "accept-language": acceptLanguage(identity),
    },
  };
}

/**
 * Opções de lançamento com a máscara aplicada. `base` mantém `--headed`,
 * `executablePath` e demais escolhas da CLI.
 */
export function deviceLaunchOptions(name: string, base: LaunchOptions = {}, deviceMask?: boolean): LaunchOptions {
  const processOptions = sharedBrowserLaunchOptions(base);
  const contextOptions = deviceContextOptions(name, base, { nativeViewport: base.headless === false, deviceMask });
  return {
    ...contextOptions,
    args: processOptions.args,
    ignoreDefaultArgs: processOptions.ignoreDefaultArgs,
  };
}

/** Cabeçalhos que dão à chave de API o mesmo dispositivo que o perfil teria. */
export function apiHeaders(name: string) {
  if (!maskEnabled()) return {} as Record<string, string>;
  const identity = identityFor(name);
  if (!identity.userAgent) return {} as Record<string, string>;
  return {
    "user-agent": identity.userAgent,
    "accept-language": acceptLanguage(identity),
  } as Record<string, string>;
}

export function apiProxy(name: string) {
  return proxyFor(name);
}
