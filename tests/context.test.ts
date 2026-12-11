import { describe, expect, test } from "bun:test";
import { optimizeContextMessages, policyForModel, sanitizeToolMessages } from "../backend/proxy/context";

describe("sanitizeToolMessages", () => {
  test("converte tool órfã, sem tool_calls antes, em resultado de usuário", () => {
    const messages = [
      { role: "user", content: "a" },
      { role: "tool", tool_call_id: "c1", content: "saída da ferramenta" },
    ];
    expect(sanitizeToolMessages(messages)).toEqual([
      { role: "user", content: "a" },
      { role: "user", content: "[Resultado de ferramenta]\nsaída da ferramenta" },
    ]);
  });

  test("normaliza tool_call_id numérico do assistente e da tool para texto", () => {
    const messages = [
      { role: "user", content: "a" },
      { role: "assistant", tool_calls: [{ id: 7, type: "function", function: { name: "t", arguments: "{}" } }] },
      { role: "tool", tool_call_id: 7, content: "resultado" },
    ];
    expect(sanitizeToolMessages(messages)).toEqual([
      { role: "user", content: "a" },
      { role: "assistant", tool_calls: [{ id: "7", type: "function", function: { name: "t", arguments: "{}" } }] },
      { role: "tool", tool_call_id: "7", content: "resultado" },
    ]);
  });

  test("preserva imagens ao converter tool órfã em resultado de usuário", () => {
    const image = { type: "image_url", image_url: { url: "https://example.com/a.png" } };
    const messages = [
      { role: "user", content: "a" },
      { role: "tool", tool_call_id: "compactada", content: [{ type: "text", text: "captura" }, image] },
    ];
    expect(sanitizeToolMessages(messages)).toEqual([
      { role: "user", content: "a" },
      {
        role: "user",
        content: [{ type: "text", text: "[Resultado de ferramenta]" }, { type: "text", text: "captura" }, image],
      },
    ]);
  });

  test("mantém tool bem formada depois de um assistant com tool_calls", () => {
    const messages = [
      { role: "user", content: "a" },
      { role: "assistant", tool_calls: [{ id: "c1", type: "function", function: { name: "t", arguments: "{}" } }] },
      { role: "tool", tool_call_id: "c1", content: "ok" },
    ];
    expect(sanitizeToolMessages(messages)).toEqual(messages);
  });
});

describe("optimizeContextMessages", () => {
  test("reserva a saída e preserva entrada importante acima do alvo em modelos de janela longa", () => {
    const messages = [
      { role: "user", content: "Objetivo" },
      { role: "assistant", content: "a".repeat(100_000) },
      { role: "user", content: "Restrição nova: preserve a configuração." },
      { role: "assistant", content: "b".repeat(80_000) },
      { role: "user", content: "Valide o resultado." },
    ];
    expect(policyForModel(200_000, 8_000).hardBudgetTokens).toBe(192_000);
    expect(optimizeContextMessages(messages, { modelContextLength: 200_000 }).messages).toEqual(messages);
    const smaller = optimizeContextMessages(messages, {
      modelContextLength: 40_000, requestedOutput: 8_000, policy: { keepRecentMessages: 2 },
    });
    expect(smaller.droppedMessages).toBe(1);
    expect(smaller.messages.filter(message => message.role === "user")).toEqual(
      messages.filter(message => message.role === "user"),
    );
    expect(smaller.tokensAfter).toBeLessThan(32_000);
  });
  test("mantém mensagens intactas abaixo do softBudgetTokens (preserva prefix cache)", () => {
    const messages = [
      { role: "system", content: "Você é um assistente." },
      { role: "user", content: "olá" },
      { role: "assistant", content: "oi" },
    ];
    const report = optimizeContextMessages(messages, {
      policy: { softBudgetTokens: 1000, hardBudgetTokens: 2000 },
    });
    expect(report.compacted).toBe(false);
    expect(report.stage).toBe("none");
    expect(report.messages).toEqual(messages);
  });

  test("aplica observation masking em resultados de ferramentas antigos e preserva os recentes", () => {
    const bigToolOutput = "linha de código\n".repeat(200);
    const messages = [
      { role: "system", content: "sys" },
      { role: "user", content: "edite o projeto" },
      { role: "assistant", content: "", tool_calls: [{ id: "1", type: "function", function: { name: "read_file", arguments: "{}" } }] },
      { role: "tool", tool_call_id: "1", content: bigToolOutput },
      { role: "assistant", content: "", tool_calls: [{ id: "2", type: "function", function: { name: "read_file", arguments: "{}" } }] },
      { role: "tool", tool_call_id: "2", content: "... [output spilled: 9000 bytes saved to /tmp/output.txt] ...\n" + bigToolOutput },
      { role: "assistant", content: "", tool_calls: [{ id: "3", type: "function", function: { name: "read_file", arguments: "{}" } }] },
      { role: "tool", tool_call_id: "3", content: "resultado recente intacto" },
    ];

    const report = optimizeContextMessages(messages, {
      policy: {
        softBudgetTokens: 100,
        hardBudgetTokens: 50_000,
        keepRecentToolResults: 1,
        minMaskChars: 100,
      },
    });

    expect(report.compacted).toBe(true);
    expect(report.stage).toBe("observation_masking");
    expect(report.maskedObservations).toBe(2);
    expect(String(report.messages[3].content)).toContain("Observação anterior omitida");
    expect(report.messages[5].content).toBe("... [output spilled: 9000 bytes saved to /tmp/output.txt] ...");
    expect(report.messages[7].content).toBe("resultado recente intacto");
    expect(report.tokensAfter).toBeLessThan(report.tokensBefore);
  });

  test("omite imagens antigas além de maxRecentImages para evitar timeouts de visão", () => {
    const messages = [
      { role: "user", content: [{ type: "image_url", image_url: { url: "data:image/png;base64,AAA" } }, { type: "text", text: "img1" }] },
      { role: "assistant", content: "ok 1" },
      { role: "user", content: [{ type: "image_url", image_url: { url: "data:image/png;base64,BBB" } }, { type: "text", text: "img2" }] },
      { role: "assistant", content: "ok 2" },
      { role: "user", content: [{ type: "image_url", image_url: { url: "data:image/png;base64,CCC" } }, { type: "text", text: "img3" }] },
    ];

    const report = optimizeContextMessages(messages, {
      policy: {
        softBudgetTokens: 10,
        hardBudgetTokens: 50_000,
        maxRecentImages: 1,
      },
    });

    expect(report.compacted).toBe(true);
    expect(report.omittedImages).toBe(2);
    expect((report.messages[0].content as any[])[0].type).toBe("text");
    expect((report.messages[2].content as any[])[0].type).toBe("text");
    expect((report.messages[4].content as any[])[0].type).toBe("image_url");
  });

  test("janela deslizante nunca deixa mensagens tool órfãs na cauda", () => {
    const messages = [
      { role: "system", content: "sys" },
      { role: "user", content: "objetivo inicial" },
      { role: "assistant", content: "passo 1 " + "a".repeat(400) },
      { role: "user", content: "continue 1 " + "b".repeat(400) },
      { role: "assistant", content: "", tool_calls: [{ id: "t1", type: "function", function: { name: "read", arguments: "{}" } }] },
      { role: "tool", tool_call_id: "t1", content: "ok" },
    ];

    const report = optimizeContextMessages(messages, {
      policy: {
        softBudgetTokens: 50,
        hardBudgetTokens: 150,
        keepRecentToolResults: 1,
        keepRecentMessages: 1,
      },
    });

    expect(report.compacted).toBe(true);
    expect(report.stage).toBe("sliding_window");
    const toolIdx = report.messages.findIndex(m => m.role === "tool");
    expect(toolIdx).toBeGreaterThan(0);
    expect(report.messages[toolIdx - 1].role).toBe("assistant");
  });
});
