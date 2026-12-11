# Benchmark of the NVIDIA Playground with MiniMax

<sub><b>English</b> · <a href="benchmark-playground.pt-BR.md">Português (BR)</a></sub>

**December 3, 2026 · `minimaxai/minimax-m3.1-flash`**

In the detailed capture with Chromium and a window, `ask` waited **16.73 s** for the **Tools** button, despite running without `--tools`. From the start of filling to the completion of the click on **Send**, **1.24 s** elapsed. The generation POST appeared **8.33 s** after the click in that capture.

## Methodology

Captures were made with the same authenticated session and the same prompt, `Quanto é 2 + 2?` ("What is 2 + 2?"), using Bun 1.4.2 and Playwright 1.64.1. Each capture opened a new context and navigated directly to MiniMax. One capture with a window detailed the waits for elements. The session file remained identical at the end of each capture.

The measurement used the same session-opening and send functions as the CLI. A monotonic clock in Bun recorded the automation milestones and the request, response, failure and navigation events emitted by Playwright. Navigation Timing and Paint Timing provided the times reported by the page. CDP was enabled to observe the first bytes of the body and the end of the response. Collection ended up to 35 s after the click, without automatically repeating the POST.

The equivalent commands to reproduce the execution modes are as follows. They run the question normally. The tables were obtained with the instrumentation described above.

```sh
bun run playground ask --account YOUR_ACCOUNT --headed --model minimaxai/minimax-m3.1-flash "Quanto é 2 + 2?"
bun run playground ask --account YOUR_ACCOUNT --model minimaxai/minimax-m3.1-flash "Quanto é 2 + 2?"
```

## Time per step

| Step | Chromium with a window | Chromium headless |
| --- | ---: | ---: |
| Start of measurement to ready context | 4.35 s | 1.33 s |
| Navigation to the first byte of the document, as reported by the page | 1.09 s | 1.16 s |
| Navigation to first paint | 2.16 s | 2.26 s |
| Navigation to `DOMContentLoaded` | 2.59 s | 3.04 s |
| Navigation to `load` | 3.79 s | 5.19 s |
| Navigation to session confirmation | 3.01 s | 4.34 s |
| Session confirmed to start of filling | 17.07 s | 25.59 s |
| Filling to click completion | 1.17 s | 1.47 s |
| Click completion to generation POST | 10.22 s | 2.06 s |

The main document returned HTTP 200 in both modes, with approximately 80 kB transferred. Each capture recorded one main document response and one additional navigation in the main frame. The capture with a window recorded that additional navigation to the same address, with no other main document response. The cause of the visual flash remained open.

### Detailed capture with window

| Wait or action | Time |
| --- | ---: |
| Button with `aria-controls="tools-side-panel"` entering the DOM | 16.73 s |
| Usage notice becoming hidden | 0.17 s |
| Privacy notice becoming hidden | 0.06 s |
| Fill the field and check the value | 0.59 s |
| Click **Send** | 0.65 s |
| Click completed to generation POST | 8.33 s |

Session export took between **1.09 s and 1.20 s** in both captures with a window. The CLI already writes the file after the generation attempt.

## Observed requests

| Metric | Chromium with a window | Chromium headless |
| --- | ---: | ---: |
| Total requests | 252 | 269 |
| Hosts | 41 | 41 |
| Scripts | 92 | 94 |
| `fetch`/`xhr` requests | 76 | 91 |
| Reported network failures | 12 | 12 |
| HTTP 4xx responses | 1 | 1 |
| HTTP 5xx responses | 0 | 0 |
| Generation POSTs observed | 1 | 1 |

The counts include resources loaded by the site and by frames until the end of the capture window. No capture received the generation POST headers within the observed period, so it was not possible to measure the first byte of the stream, the first token or the full generation time.

## Limits of the comparison

These are individual samples, with two runs in windowed mode. The benchmark does not include manual use of the site, CPU or memory consumption and does not validate the 5× consumption-reduction goal. The difference in request counts indicates what Playwright observed in each run.

## Cold tab and ready tab

A second measurement used headless Chromium, the same authenticated session and the same prompt. The order was cold, ready, ready, cold. In the cold tab, counting began before the context opened. In the ready tab, it began after the browser opened the model and showed the profile and the Tools button. The preparation done before the request took 22.98 s and 25.69 s.

| Until the start of the POST | Run 1 | Run 2 | Average |
| --- | ---: | ---: | ---: |
| Cold tab | 34.59 s | 37.02 s | 35.81 s |
| Ready tab | 13.45 s | 11.85 s | 12.65 s |

All POSTs received HTTP 200. The average time to headers was 38.13 s in the cold tab and 15.09 s in the ready tab. The trial measured the ready tab directly, with the same send flow used by the proxy. A separate local test checks whether the pool starts preparing the next tab before the in-flight POST receives the headers.
