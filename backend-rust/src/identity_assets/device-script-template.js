(() => {
  const data = __DATA_JSON__;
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
      define(Navigator.prototype, "appVersion", data.userAgent.replace(/^Mozilla\//, ""));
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
})();
