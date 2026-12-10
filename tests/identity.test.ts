import { afterEach, expect, test } from "bun:test";
import {
  apiHeaders, chromiumBuild, deviceContextOptions, deviceLaunchOptions, deviceScript,
  hasConfiguredProxy, hostOs, identityFor, identityVariant, maskEnabled, proxyFor, resetIdentityVariant,
  rotateIdentity, sharedBrowserLaunchOptions,
} from "../backend/identity";

const touched = new Set<string>();
function setEnv(name: string, value: string | undefined) {
  touched.add(name);
  if (value === undefined) delete process.env[name];
  else process.env[name] = value;
}

afterEach(() => {
  for (const name of touched) delete process.env[name];
  touched.clear();
  delete process.env.PLAYGROUND_DEVICE_MASK;
});

test("a identidade é estável por conta e diferente entre contas", () => {
  const first = identityFor("equipe-a");
  const again = identityFor("equipe-a");
  expect(again).toBe(first);
  expect(identityFor("equipe-b").name).not.toBe(first.name);
  expect(identityFor("equipe-c").name).not.toBe(identityFor("equipe-a").name);
  for (const account of ["default", "equipe-a", "equipe-b"]) {
    const identity = identityFor(account);
    expect(identity.languages[0]).toBe(identity.locale);
    expect(identity.screen.width).toBeGreaterThan(identity.viewport.width - 1);
    expect(identity.viewport.height).toBeLessThan(identity.screen.height);
  }
});

test("fuso e idioma podem ser fixados para casar com o proxy", () => {
  setEnv("PLAYGROUND_TIMEZONE_NOVA", "Asia/Tokyo");
  setEnv("PLAYGROUND_LOCALE_NOVA", "ja-JP");
  const identity = identityFor("nova");
  expect(identity.timezone).toBe("Asia/Tokyo");
  expect(identity.locale).toBe("ja-JP");
  expect(identity.languages).toEqual(["ja-JP", "ja", "en"]);
});

test("o user agent acompanha o Chromium instalado e não expõe headless", () => {
  const identity = identityFor("default");
  if (chromiumBuild() === null) return;
  expect(identity.userAgent).toContain("Chrome/" + chromiumBuild());
  expect(identity.userAgent).not.toContain("Headless");
  expect(identity.userAgent).not.toContain("Electron");
});

test("as opções de lançamento mascaram tela, fuso, GPU e WebRTC", () => {
  const options = deviceLaunchOptions("equipe-a", { headless: true });
  const identity = identityFor("equipe-a");
  expect(options.headless).toBe(true);
  expect(options.viewport).toEqual(identity.viewport);
  expect(options.screen).toEqual(identity.screen);
  expect(options.timezoneId).toBe(identity.timezone);
  expect(options.locale).toBe(identity.locale);
  expect(options.userAgent).toBe(identity.userAgent ?? undefined);
  expect(options.args).toContain("--force-webrtc-ip-handling-policy=disable_non_proxied_udp");
  expect(options.args).toContain("--disable-blink-features=AutomationControlled");
  expect(options.ignoreDefaultArgs).toContain("--enable-automation");
  expect(options.ignoreDefaultArgs).not.toContain("--disable-background-timer-throttling");
  expect(options.ignoreDefaultArgs).not.toContain("--disable-backgrounding-occluded-windows");
  expect(options.ignoreDefaultArgs).not.toContain("--disable-renderer-backgrounding");
  expect(new Headers(options.extraHTTPHeaders).get("accept-language")).toContain(identity.languages[0]);
});

test("alinhamento de SO mantém presets distintos sem contradição de plataforma", () => {
  const expectedOs = hostOs();
  const names = new Set(["equipe-a", "equipe-b", "equipe-c"].map(account => identityFor(account).name));
  expect(names.size).toBe(3);
  for (const account of ["equipe-a", "equipe-b", "equipe-c"]) {
    expect(identityFor(account).os).toBe(expectedOs);
  }
});

test("o script cobre WebGL, plataforma e WebDriver", () => {
  const script = deviceScript("equipe-b");
  const identity = identityFor("equipe-b");
  expect(script).toContain("webdriver");
  expect(script).toContain("37445");
  expect(script).toContain(identity.webglRenderer);
  expect(script).toContain(JSON.stringify(identity.languages));
});

test("o Chromium com janela usa o viewport nativo", () => {
  const options = deviceLaunchOptions("equipe-a", { headless: false });
  expect(options.viewport).toBeNull();
  expect(options.screen).toBeUndefined();
  expect(options.deviceScaleFactor).toBeUndefined();
  expect(deviceScript("equipe-a", true)).toContain('"nativeViewport":true');
});

test("PLAYGROUND_DEVICE_MASK=off mantém apenas o proxy e o WebRTC", () => {
  expect(maskEnabled()).toBe(true);
  setEnv("PLAYGROUND_DEVICE_MASK", "off");
  expect(maskEnabled()).toBe(false);
  const options = deviceLaunchOptions("default", { headless: true });
  expect(options.userAgent).toBeUndefined();
  expect(options.viewport).toBeUndefined();
  expect(options.args).toContain("--force-webrtc-ip-handling-policy=disable_non_proxied_udp");
  expect(apiHeaders("default")).toEqual({});
});

test("o proxy pode ser direto, por conta ou sorteado de uma lista", () => {
  setEnv("PLAYGROUND_PROXY", "http://shared.example:8080");
  expect(proxyFor("default")).toBe("http://shared.example:8080");

  setEnv("PLAYGROUND_PROXY_EQUIPE_B", "socks5://user:pass@127.0.0.1:9050");
  expect(proxyFor("equipe-b")).toBe("socks5://user:pass@127.0.0.1:9050");

  delete process.env.PLAYGROUND_PROXY;
  setEnv("PLAYGROUND_PROXIES", "http://a.example:1,http://b.example:2");
  expect(proxyFor("equipe-b")).toBe("socks5://user:pass@127.0.0.1:9050");
  const first = proxyFor("conta-1");
  expect(first === "http://a.example:1" || first === "http://b.example:2").toBe(true);
  expect(proxyFor("conta-1")).toBe(first);

  const options = deviceLaunchOptions("conta-1");
  expect(options.proxy?.server).toBe(first);
});

test("a chave de API herda o user agent do dispositivo", () => {
  const identity = identityFor("NVIDIA_API_KEY");
  const headers = apiHeaders("NVIDIA_API_KEY");
  if (!identity.userAgent) return;
  expect(headers["user-agent"]).toBe(identity.userAgent);
  expect(headers["accept-language"]).toContain(identity.languages[0]);
});

test("rotacionar troca o preset e o proxy da lista, mantendo a conta autenticada", () => {
  setEnv("PLAYGROUND_PROXIES", "http://a.example:1,http://b.example:2,http://c.example:3");
  const before = identityFor("rotacao");
  const proxyBefore = proxyFor("rotacao");
  expect(identityVariant("rotacao")).toBe(0);

  rotateIdentity("rotacao");
  const after = identityFor("rotacao");
  expect(identityVariant("rotacao")).toBe(1);
  expect(after.name).not.toBe(before.name);
  expect(proxyFor("rotacao")).not.toBe(proxyBefore);
  expect(apiHeaders("rotacao")["user-agent"]).toBe(after.userAgent ?? undefined);

  resetIdentityVariant("rotacao");
  expect(identityFor("rotacao")).toBe(before);
  expect(proxyFor("rotacao")).toBe(proxyBefore);
});

test("separa opções de processo e de contexto isolado para o Chromium compartilhado", () => {
  setEnv("PLAYGROUND_PROXY_EQUIPE_B", "http://proxy.example:8080");
  expect(hasConfiguredProxy()).toBe(true);

  const browserOpts = sharedBrowserLaunchOptions({ headless: true }, { perContextProxy: true });
  expect(browserOpts.headless).toBe(true);
  expect(browserOpts.args).toContain("--disable-blink-features=AutomationControlled");
  expect(browserOpts.args).toContain("--force-webrtc-ip-handling-policy=disable_non_proxied_udp");
  expect(browserOpts.args).toContain("--disable-dev-shm-usage");
  expect(browserOpts.args).toContain("--js-flags=--max-old-space-size=256");
  expect(browserOpts.ignoreDefaultArgs).toContain("--enable-automation");
  expect((browserOpts as Record<string, unknown>).viewport).toBeUndefined();

  const headedOpts = sharedBrowserLaunchOptions({ headless: false });
  expect(headedOpts.args).not.toContain("--js-flags=--max-old-space-size=256");

  const ctxA = deviceContextOptions("equipe-a");
  const ctxB = deviceContextOptions("equipe-b");
  const idA = identityFor("equipe-a");
  const idB = identityFor("equipe-b");
  expect(ctxA.viewport).toEqual(idA.viewport);
  expect(ctxB.viewport).toEqual(idB.viewport);
  expect(ctxA.timezoneId).toBe(idA.timezone);
  expect(ctxB.timezoneId).toBe(idB.timezone);
  expect(ctxA.proxy).toBeUndefined();
  expect(ctxB.proxy?.server).toBe("http://proxy.example:8080");
  expect(new Headers(ctxA.extraHTTPHeaders).get("accept-language")).toContain(idA.languages[0]);
  expect(new Headers(ctxB.extraHTTPHeaders).get("accept-language")).toContain(idB.languages[0]);
});
