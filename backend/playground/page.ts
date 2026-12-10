import type { Page, Request } from "playwright";
import { adapters, defaultModel, type Model } from "../models";

export const predictionPattern = /^https:\/\/buildapi\.ngc\.nvidia\.com\/v2\/predict\//;

export class GenerationNotStartedError extends Error {}

const sleep = (ms: number) => new Promise<void>(resolve => { setTimeout(resolve, ms); });

export async function playgroundSignedIn(page: Page) {
  if (new URL(page.url()).origin !== "https://build.nvidia.com") return false;
  // shortcut: usa o botão autenticado da NVIDIA, revise o seletor se o cabeçalho mudar.
  return page.locator('header button[aria-label="Profile"]:visible').first().isVisible().catch(() => false);
}

function generationEvents(body: string, streaming: boolean) {
  const payloads = streaming
    ? body.split(/\r?\n/).filter(line => line.startsWith("data:")).map(line => line.slice(5).trim())
    : [body];
  return payloads.filter(data => data && data !== "[DONE]").map(data => JSON.parse(data));
}

/**
 * Os avisos do Playground aparecem por modelo, não por sessão. Sem isto, o
 * primeiro acesso a um modelo novo quebra a geração em vez de seguir viagem.
 */
export async function acceptConsent(page: Page, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  const acknowledge = page.locator("dialog[open] button").filter({ hasText: /^Acknowledge & Continue$/ }).first();
  const privacy = page.locator("#onetrust-banner-sdk, #onetrust-pc-sdk").filter({ visible: true });
  const accept = page.locator("#onetrust-accept-btn-handler").first();
  while (Date.now() < deadline) {
    let acted = false;
    if (await acknowledge.isVisible().catch(() => false)) {
      if (await acknowledge.click({ timeout: 5_000 }).then(() => true).catch(() => false)) acted = true;
    }
    if (await privacy.count().catch(() => 0)) {
      if (await accept.isVisible().catch(() => false)) {
        if (await accept.click({ timeout: 5_000 }).then(() => true).catch(() => false)) acted = true;
      }
    }
    if (!acted) return;
    await sleep(150);
  }
}

export async function submitPrompt(page: Page, prompt: string, headed: boolean, tools: boolean, setStage: (stage: string) => void = () => {}) {
  const consent = page.locator("dialog[open] button").filter({ hasText: /^Acknowledge & Continue$/ });
  const privacy = page.locator("#onetrust-banner-sdk, #onetrust-pc-sdk").filter({ visible: true });
  const toolsButton = page.locator('button[aria-controls="tools-side-panel"]');
  const clearNotices = async () => {
    if (headed) {
      await Promise.all([
        consent.first().waitFor({ state: "hidden", timeout: 60_000 }),
        privacy.first().waitFor({ state: "hidden", timeout: 60_000 }),
      ]);
      return;
    }
    await acceptConsent(page, 20_000);
    if (await consent.first().isVisible().catch(() => false)) {
      throw new Error("Aviso de uso pendente (Acknowledge & Continue).");
    }
    if (await privacy.count().catch(() => 0)) {
      throw new Error("O aviso de privacidade está aberto. Escolha sua preferência na janela.");
    }
  };
  if (tools) await toolsButton.waitFor({ state: "attached", timeout: 30_000 });
  if (headed) console.error("O CLI vai preencher e enviar o prompt. Conclua qualquer aviso ou verificação na janela.");
  await clearNotices();

  if (tools) {
    setStage("ativar as ferramentas");
    const panel = page.locator("#tools-side-panel");
    const toggle = panel.getByRole("switch", { name: /Activate All Tools|tools enabled/i });
    for (let attempt = 0; ; attempt++) {
      await toolsButton.click({ timeout: 10_000 });
      try {
        await toggle.check({ timeout: 5_000 });
        break;
      } catch (error) {
        // As opções do modelo podem substituir o painel durante a inicialização.
        if (attempt > 0 || await panel.isVisible()) throw error;
      }
    }
    await panel.getByRole("button", { name: "Close Side Panel" }).click({ timeout: 10_000 });
    await panel.waitFor({ state: "hidden", timeout: 10_000 });
  }

  setStage("preencher o campo do chat");
  const textbox = page.getByRole("textbox", { name: "chat prompt", exact: true });
  const send = page.getByRole("button", { name: "Send", exact: true });
  const readyToSend = page.getByRole("button", { name: "Send", exact: true, disabled: false });
  const text = prompt.replace(/\r\n?/g, "\n");
  await textbox.fill(text, { timeout: 10_000 });
  if (!tools) {
    // O textarea pode aceitar o texto antes de o React processar eventos de input.
    await readyToSend.or(toolsButton).first().waitFor({ state: "attached", timeout: 30_000 });
    await clearNotices();
    if (!await send.isEnabled() || await textbox.inputValue() !== text) {
      await textbox.clear({ timeout: 10_000 });
      await textbox.fill(text, { timeout: 10_000 });
    }
    if (!await send.isEnabled()) {
      await readyToSend.waitFor({ state: "attached", timeout: 1_500 }).catch(() => {});
      if (!await send.isEnabled()) {
        await clearNotices();
        await textbox.clear({ timeout: 10_000 });
        await textbox.fill(text, { timeout: 10_000 });
      }
    }
  }
  if (await textbox.inputValue() !== text) {
    throw new Error("O campo do chat não reteve o prompt completo.");
  }
  setStage("clicar em Send");
  await send.click({ timeout: 10_000 });
  setStage("aguardar a requisição de geração");
}

export async function ask(
  page: Page, prompt: string, headed: boolean, tools: boolean, navigate = true, model: Model = defaultModel,
  timeout = headed ? 300_000 : tools ? 180_000 : 90_000,
) {
  if (navigate) await page.goto(adapters[model].page, { waitUntil: "domcontentloaded", timeout: 30_000 });
  const hint = "Para interagir com a página, use bun run playground ask --headed com o mesmo prompt.";
  const matches = (request: Request) => predictionPattern.test(request.url()) && request.method() === "POST";
  let stage = "preparar o chat";
  const isFinal = async (request: Request) => {
    if (!matches(request)) return false;
    const response = await request.response();
    if (!response?.ok()) return true;
    const streaming = response.headers()["content-type"]?.includes("text/event-stream") ?? false;
    const events = generationEvents(await response.text(), streaming);
    if (events.some(event => event.error)) return true;
    if (!events.some(event => event.choices?.[0]?.finish_reason === "tool_calls")) return true;
    stage = "aguardar a resposta após a chamada de ferramenta";
    return false;
  };
  let response;
  let requestStarted = false;
  const observeRequest = (request: Request) => { if (matches(request)) requestStarted = true; };
  page.on("request", observeRequest);
  try {
    const [completed] = await Promise.all([
      Promise.race([
        page.waitForEvent("requestfinished", { predicate: isFinal, timeout }),
        page.waitForEvent("requestfailed", { predicate: matches, timeout }).then(request => {
          throw new Error(`Requisição interrompida pelo navegador (${request.failure()?.errorText}).`);
        }),
      ]),
      submitPrompt(page, prompt, headed, tools, value => { stage = value; }).catch(error => {
        if (!headed || page.isClosed() || stage !== "clicar em Send") throw error;
        console.error("O prompt foi preenchido. Se necessário, feche os avisos e clique em Send na janela.");
      }),
    ]);
    response = await completed.response();
  } catch (error) {
    if (headed && page.isClosed()) {
      throw new Error("A janela fechou antes de o CLI receber a resposta. Na próxima execução, deixe a janela aberta até a resposta aparecer no terminal.");
    }
    const detail = error instanceof Error ? error.message.split("\n")[0] : String(error);
    if (!requestStarted && stage === "aguardar a requisição de geração"
      && error instanceof Error && error.name === "TimeoutError") {
      throw new GenerationNotStartedError(`O navegador não registrou o POST de geração. ${detail} ${hint}`);
    }
    throw new Error(`Falha ao ${stage}. ${detail} ${hint}`);
  } finally {
    page.off("request", observeRequest);
  }

  if (!response?.ok()) {
    const status = response?.status() ?? "indisponível";
    const problem = await response?.json().catch(() => null);
    const captcha = problem?.detail === "Captcha required" ? " CAPTCHA exigido." : "";
    throw new Error(`A NVIDIA recusou a requisição (HTTP ${status}).${captcha} ${hint}`);
  }
  const body = await response.text();
  if (!response.headers()["content-type"]?.includes("text/event-stream")) {
    if (!navigate) return body;
    const result = JSON.parse(body);
    const choice = result.choices?.[0];
    if (choice?.finish_reason !== "stop" || typeof choice.message?.content !== "string") {
      throw new Error("Resposta de geração incompleta.");
    }
    return choice.message.content;
  }
  let answer = "";
  let finishReason;
  for (const event of generationEvents(body, true)) {
    if (event.error) throw new Error("A NVIDIA retornou um erro durante a geração.");
    finishReason = event.choices?.[0]?.finish_reason ?? finishReason;
    answer += event.choices?.[0]?.delta?.content ?? "";
  }
  if (!answer || (navigate && finishReason !== "stop")) throw new Error("Resposta de geração incompleta.");
  return answer;
}
