# Using the main browser through an extension

<sub><b>English</b> · <a href="extensao-navegador.pt-BR.md">Português (BR)</a></sub>

## Summary

It is technically possible to create an auxiliary extension, but it **is neither a simple replacement nor necessarily faster** than the Chromium controlled by the backend over CDP. Generation requires an authenticated Playground document and a fresh hCaptcha token per request. A background extension, by itself, does not eliminate these requirements.

The recommended option remains the current dedicated profile. If reusing the main browser is indispensable, an extension can be evaluated as a separate experiment, with a fallback to the current mode.

## What an extension could do

A possible architecture would have three parts:

1. **Extension**: receives requests from the proxy and talks to a Playground page.
2. **Native messaging host**: small local process that connects the extension to the proxy, since an extension should not open an arbitrary TCP server. A WebSocket to `127.0.0.1` can also be considered, with strict origin validation.
3. **Current proxy**: keeps the OpenAI/Anthropic endpoints, the queue, tool conversion and streaming.

The real browser would already have cookies, cache, hCaptcha loaded and a less artificial environment. This could reduce navigation and hydration, but it would not remove generation time or NVIDIA's rate limit.

## Important constraints

### Background does not mean invisible page

Manifest V3 limits service workers and background documents. Firefox and Chromium have differences in lifecycle and APIs. A service worker can be suspended and does not offer the Playground's full DOM.

A real tab remains the most compatible alternative for keeping the official application hydrated. The tab can be dedicated and reused, but there is no cross-browser guarantee of creating a completely invisible tab. Minimizing a window, hiding a tab or keeping a worker active indefinitely should not be a project requirement.

### hCaptcha is not automatic just because it is in the main browser

The token is single-use and must be obtained for every attempt. The real browser can reduce friction, but interactive challenges remain possible. The extension must not try to bypass the captcha: when there is a challenge, it must signal that user action is required.

### Offscreen document is not a universal solution

Chromium offers offscreen documents for some use cases, but this does not guarantee that the Playground application, its iframes and hCaptcha work in that context. Firefox does not offer the same API. This alternative would require a prototype before any compatibility commitment.

### Navigation and privacy

The extension must not read other tabs, change navigation or send cookies to the proxy. Permissions should be restricted to `build.nvidia.com`, the necessary NVIDIA endpoints and the local channel. The user must explicitly install and enable the integration.

## Acceptable behavior for an experiment

- no tab opened repeatedly in the background;
- a single dedicated tab, created only by user action;
- no changes to existing tabs;
- reconnection and queue in the proxy, without multiple simultaneous generations;
- a button to disconnect and erase the integration's local state;
- explicit failure when the dedicated tab does not exist or there is an interactive captcha;
- automatic fallback to the dedicated backend-controlled Chromium profile;
- no cookie or token persisted by the extension.

## Decision

Not to implement this now. The expected gain is mainly the reuse of a hot page, a benefit the page pool already aims to offer without modifying the personal browser. An extension becomes worth a prototype if headless mode presents frequent captchas or if the dedicated session proves unstable.

If that happens, the first prototype must measure separately:

1. time to the hCaptcha token;
2. frequency of interactive challenge;
3. time to the first token;
4. frequency of 429/529;
5. visible impact on navigation.

Without these measurements, replacing the current driver with an extension would add complexity without evidence of improvement.
