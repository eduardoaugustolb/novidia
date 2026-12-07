import { describe, expect, test } from "bun:test";
import { optimizeContextMessages } from "../src/proxy/context";

describe("optimizeContextMessages", () => {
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
      { role: "tool", tool_call_id: "2", content: bigToolOutput },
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
    expect(String(report.messages[5].content)).toContain("Observação anterior omitida");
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
